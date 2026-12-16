# BGCM 融入规划（v2 · 已收口）

- **日期**：2026-12-12（v1 提案 / v2 拍板并落地 P1 部分）
- **来源**：视频「美股百强广度轮动」三步规则（AI QUANT EP.06）的抽象化提案
- **前置结论**：`docs/rv2-iteration-plan.md` 的 L2 门强度标定、`crates/core-domain/src/state_policy.rs` 的 G3 统一映射
- **状态**：第 5 节 5 个决策已全部拍板（见第 7 节）。P1 的代码部分已落地；P2/P3 **主动延后**；P4 **搁置**；P5 **被自身验收门否决，不上线**。

---

## 0. 摘要（四句话）

1. 视频的四步里，**三步在你这套数据上当场失效**：集中到 2 只在 CN 全历史是 K 网格里第二差的选择；单调广度门在 CN 上等价于噪声；"清仓"在现有回测语义里**结构上不存在**。
2. P5 上线前的离线体检又否掉了第四步：**"高波动排雷"也不成立**——被排掉的高 ATR 组反而是收益最高的一组（§2.5）。
3. 真正交付的只有一件：**`max_holdings` 3 → 4**，四个窗口回撤全部改善（−5.42 / −2.47 / −0.97 / −2.36pp），收益与 Sharpe 在噪声内。已落地为 `core_domain::DEFAULT_MAX_HOLDINGS`。
4. 其余全部冻结：P2/P3 延后、P4 搁置、P5 不上线。下一步是 2026-12-14 的真实实盘，不是继续加模块。

---

## 1. 现有架构事实（读码结论）

### 1.1 门控链只有一条，且它管的是"能不能买"，不是"要不要卖"

```
macro 数据 → MarketRegimeSnapshot → StrategyState(5 态)
                                        │
                          core_domain::state_policy::StatePolicy   ← G3 唯一真源
                                        │  limits(state, configured_max) -> (max_holdings, exposure)
                    ┌───────────────────┴────────────────────┐
        backtest_engine::run_signal_backtest        app_service::analyze_preclose
        capital_multiplier = exposure               limits.max_holdings（只截候选数量）
```

关键事实（`crates/backtest-engine/src/lib.rs`）：

- `capital_multiplier = limits.exposure` 只作用于**新开仓预算**：`available_capital = initial_capital * capital_multiplier`。
- **降档永不强平**。这条被 `g3_policy_tests::downgrade_never_liquidates_existing_positions` 锁死，注释明确写 "A downgrade must not liquidate existing positions"。
- 因此 `t3-strong` 的 `NoTrade=(0, 0.0)` 实际效果不是"清仓"，而是"停止买入 + 存量吃到自己发卖出信号为止"。

> **这是最要紧的一条：视频的"跌破防线清仓"在本系统里没有对应实现路径，不是参数问题，是能力缺失。**

### 1.2 回测引擎完全不知道广度存在

`grep -rn "breadth|environment" crates/backtest-engine/src/` → **0 命中**。

广度目前只流进两个地方：

| 消费方 | 用法 | 位置 |
|---|---|---|
| environment_score | `breadth_momentum_score(delta) * 0.15`，再映射成 `environment_label`（supportive…stressed） | `app-service/src/breadth.rs` + `lib.rs` |
| LLM BreadthContext | 阈值 `30 / 50 / -10 / -5` 硬编码分类成 Collapsed/Weakening/Strong | `llm-context/src/builder.rs:72` |

两者都**不进入任何仓位计算**。所以"广度 → 暴露"这条路，当前是完全断的。

### 1.3 广度有三分身、一个断点

| 位置 | 状态 | 说明 |
|---|---|---|
| `app-service/src/breadth.rs` | **唯一活着的实现** | 池内收盘 > MA30 的比例；产出 `breadth_pct / sma5 / 5d_delta / 60d 区间位置 / state`；已落库 `quant.environment_snapshot` |
| `market-state-extractor::BreadthObservation` | **声明但从不填充** | `with_breadth()` 在 crates 内无任何生产调用方（只有 execution-replay 测试） |
| `core-domain::research::breadth` | **空占位** | Invariant-09 明确：这是架构意图，不是技术债 |

数据可用性已确认：`environment_snapshot` 覆盖 `2020-01-02 ~ 2026-12-11`，1760 个交易日 × CN/HK/GLOBAL 三 scope。**广度历史不需要补数**，可以直接进回测。

### 1.4 LLM / skill 面的边界（决定了东西往哪放）

- **ADR-106**：`config/prompts.toml` 的 persona 只承载视角指令，禁止阈值、评分规则、if/then、仓位比例。→ **BGCM 的任何规则都不能写进 prompt，必须落在代码里。**
- `research-skills` 是 SKILL.md 驱动的声明式技能（front matter 含 trigger/inputs/outputs/confidence_model/failure_modes/evaluation_metrics），它负责"如何叙述与解释"，不负责"如何算"。→ 新策略不需要新 skill，需要的是 `core-domain::research` 里的纯函数 + 一个 `ReasonTag`。
- `config/scenarios.toml` 只是四策略消费层权重，`never enter final_score / signal_label`。→ 不要试图把广度塞进 scenario 权重。

### 1.5 顺手发现的两个现存瑕疵（与本规划相邻，可择机修）

- `analyze_preclose` 用 `core_domain::StatePolicy::default()` **硬编码**，而 CLI 允许 `--state-policy t1/t3`。→ 回测用 t1、实盘用 t2 的 G3 残余漂移仍然存在。
- `breadth_state` 分类先看 60 日区间位置（`<=0.20` / `>=0.80` 直接返回 near_local_low/high），实际样本里 `near_local_high + near_local_low = 964/1683 天（57%）`，即该标签**主要表达"处于区间上下沿"，不是"广度高或低"**。

---

## 2. 我跑出来的证据

全部来自 `target/release/quant-cli.exe` 与本地 ClickHouse（`quant-clickhouse`），非估算。

### 2.1 广度水平 → 未来 20 日收益（CN，000300，2020-01~2026-12）

| breadth_pct 分档 | n | 平均 fwd20 | 胜率 |
|---|---|---|---|
| < 25 | 536 | **+0.39%** | 46.5% |
| 25–40 | 230 | +0.06% | 45.2% |
| 40–55 | 155 | **−0.87%** | 38.1% |
| 55–70 | 205 | **−0.96%** | 38.0% |
| ≥ 70 | 537 | **+0.53%** | 53.4% |

**U 形，非单调。** 视频的"多数走强满仓"对应 ≥55 这两档，一档为负一档为正；而它要"清仓"的 <25 档，恰恰是正收益且样本最大的一档。

### 2.2 广度状态标签 → 未来 20 日收益（同窗口）

| state | n | 平均 fwd20 | 胜率 |
|---|---|---|---|
| near_local_high | 454 | **+0.73%** | 54.2% |
| weak (<35) | 69 | +0.41% | 49.3% |
| near_local_low | 497 | +0.15% | 46.3% |
| weakening | 247 | −0.01% | 44.5% |
| neutral | 87 | −0.83% | 36.8% |
| strong (>65) | 43 | **−1.15%** | 48.8% |

`strong`（广度高）是**最差**档。如果再叠上 5 日变化分档（−20/−10/−3/3/10/+）看，同样无单调关系。

### 2.3 广度门控的权益曲线对照（CN，000300，2020-01~2026-12，空仓计 0 收益）

| 变体 | 累计收益 | 平均暴露 |
|---|---|---|
| 买入持有 | −2.6% | 100% |
| 视频式单调门（≥55 满仓 / ≥40 减半 / 否则清仓） | −2.2% | 49.1% |
| U 形门（<25 满 / <40 半 / <70 三成 / ≥70 满） | +2.2% | 77.8% |
| 仅崩塌门（<20 且 5dΔ<−10 → 空仓） | +1.8% | 90.0% |

**结论：在 CN 单指数上，广度门控的收益差在 ±2~3pp 量级，七年跨度内不足以区别于噪声。** 它可能改善风险调整后的表现（因为平均暴露更低），但**没有任何证据支持它有 alpha**。这与 RV2 已测出的"门强度倒 U 形、强门最差"是同一现象的两个侧面。

### 2.4 干净基准窗口复核（`--from 2020-01-01`，2026-12-12 补跑）

v1 漏了 §0 约定的干净窗口。补跑结果：

| 窗口 | K=3 | K=4 | 差 |
|---|---|---|---|
| CN 2020-01-01+（T2） | CAGR 10.44% / MDD 25.91% / Sharpe 0.589 / 125 笔 | CAGR 10.36% / MDD **23.44%** / Sharpe 0.587 / 143 笔 | MDD **−2.47pp**，CAGR −0.08pp，Sharpe −0.002 |

方向与另外三个窗口一致：**回撤改善，收益与 Sharpe 在噪声内**。至此 K=4 在 **四** 个窗口（CN 全历史、CN 2020+、CN 2023+、GLOBAL 全历史）里回撤全部改善，累计 −5.42 / −2.47 / −0.97 / −2.36pp。

### 2.5 P5 上线前离线体检 —— 掩码被自身验收门否决（G-P5.2 不通过）

P5 原设计是"横截面 `atr14/close` 分位 > 90% 的标的否决入场"。按 pre-registered 纪律，先在 CN 全样本（2020+，`daily_bar × indicator_snapshot`，fwd20，重叠窗口 eff_n 见表）上验证"被排掉的组是否真的更差"：

| `atr14/close` 绝对值分档 | n | 平均 fwd20 | 中位 fwd20 | 胜率 | 5% 分位 |
|---|---|---|---|---|---|
| ≥ 6% | 314 | **+12.65%** | **+2.44%** | 56.1% | −18.17% |
| 4.5–6% | 1,209 | +2.00% | +1.87% | 56.9% | −18.34% |
| 3–4.5% | 8,562 | −0.13% | −0.60% | 47.4% | −15.92% |
| 2–3% | 17,830 | +0.47% | −0.87% | 45.7% | −11.71% |
| < 2% | 20,294 | +0.67% | +0.14% | 49.7% | **−8.08%** |

横截面分位版（top10% / 80–90% / 50–80% / bottom50%）的平均 fwd20 是 **+1.59 / +0.64 / +0.27 / +0.48%**，形态同上：**高波动组不是最差，而是最好**；最差的是中波动带（3–4.5%）。

高波动组构成（`atr14/close ≥ 6%` 的持仓日）：通信ETF 117、半导体ETF 101、159995 54、人工智能ETF 40、科创50 17、科创100 14 —— **全是 2024–2026 这轮行情的领涨品种**。也就是说，在这个 ETF/指数池里，"高 ATR"是**龙头与趋势的代理变量**，不是"妖股"的代理变量。

5 日涨跌幅分解同样反向：

| ret5 分档 | n | 平均 fwd20 | 中位 | 胜率 |
|---|---|---|---|---|
| ≥ +15% | 303 | +1.99% | +1.04% | 54.5% |
| −8% ~ −15% | 1,077 | +3.68% | +3.43% | 64.2% |
| ≤ −15% | 93 | **+13.27%** | +12.30% | 67.7% |

"追涨的危险 / 接飞刀的危险"在这个池子里都不成立：**暴跌组是收益最高的一组**（超跌反转），与 2.1 里"广度 < 25 档正收益"是同一个 A 股均值回归特征。

**判定：G-P5.2 不通过 → P5 不上线。** v1 里"P5 低成本高确定性"的假设是错的；它是一条会削掉最肥收益组的掩码。唯一还站得住的用法是把高 ATR 当**波动预算**（同样信号给更小仓位）而非**入场否决**，而这需要组合层面的证据，不在本阶段。

### 2.6 集中度网格（CN 全历史 2017–2026，t2-weak，费 0.10% 滑 0.05%）

| max_holdings | CAGR | MaxDD | Sharpe | 笔数 |
|---|---|---|---|---|
| 1 | 4.19% | 33.42% | 0.302 | 73 |
| **2（视频选择）** | 6.51% | 31.59% | 0.455 | 132 |
| 3（当前默认） | 8.76% | 27.51% | 0.532 | 189 |
| **4** | **9.29%** | **22.09%** | **0.615** | 197 |
| 6 | 8.30% | 24.80% | 0.578 | 251 |
| 8 | 7.46% | 25.65% | 0.526 | 303 |

倒 U 形，峰值 K=4。**K=2 在收益与回撤上双双劣于 K=3/K=4**，"只买最强 2 只"在你这套信号上是反向操作。

跨窗口/跨 scope 复核：

| 窗口 | K=3 | K=4 |
|---|---|---|
| CN 全历史 | 8.76% / 27.51% / 0.532 | **9.29% / 22.09% / 0.615** |
| CN 2023+ | **17.29% / 22.61% / 0.960** | 16.96% / 21.64% / 0.935 |
| GLOBAL 全历史 | 5.69% / 35.49% / 0.373 | **6.25% / 33.13% / 0.421** |

诚实读法：**峰值 K=4 很可能是噪声**（8 次试验选 1），但两个稳健结论成立——
(a) 回撤在三个窗口里 K=4 都更小（−5.4pp / −1.0pp / −2.4pp）；
(b) **K ≤ 2 明确有害**，这一点不依赖峰值位置。

---

## 3. 视频四步 → 融入判定

| 视频步骤 | 判定 | 理由 | 归宿 |
|---|---|---|---|
| STEP 01 广度定总仓位 | **改造后部分可搬** | 单调映射被 2.1/2.3 否证；U 形与仅崩塌门才有非负证据，但幅度在噪声内 | P2 通路 + P3 标定 |
| STEP 02 波动率排雷 | **可搬** | 与现有 `ExecutionState::Avoid` / `ReasonTag` 天然契合，属否决入场而非评分，不污染 final_score | P5 |
| STEP 03 最强 2 只集中 | **不可搬，且方向相反** | 2.6 显示 K=2 劣于 K≥3 | 反向采纳 → P1 的 K=4 |
| "跌破防线清仓" | **需要新能力** | 现有语义降档不平仓，`downgrade_never_liquidates_existing_positions` 锁死 | P4，需 ADR |
| 十年 101 倍 / Sharpe 1.48 | **不引用** | 池成分时点与基准均未披露，`15.4x` 的等权基准本身不可信 | 仅作为问题意识的来源 |

---

## 4. 分阶段规划

原则：沿用 RV2 的纪律——**先离线体检再动 Rust；一次只改一处；每阶段有预注册验收门；默认值变更必须能回滚**。所有新计算落 `core-domain::research`（Invariant-09），不新建平行资产。

### P0 · 事实裁定（已完成，无需开发）

产出即本文件第 2 节。**不需要你做任何事**，但它改变了后面所有阶段的优先级：广度门从"核心"降级为"待证"，集中度从"照搬"改为"反向"。

---

### P1 · 集中度标定 K=4（✅ 2026-12-12 已落地）

**目标**：把 `max_holdings` 默认值从 3 改为 4。

**实际改动面（比原计划更彻底：收敛成唯一常量，不是散改 3 个字面量）**：
- `crates/core-domain/src/state_policy.rs`：新增 `pub const DEFAULT_MAX_HOLDINGS: usize = 4`，附四窗口证据注释
- `apps/cli/src/main.rs`：`#[arg(long, default_value_t = core_domain::DEFAULT_MAX_HOLDINGS)]`
- `crates/backtest-engine/src/lib.rs`：`BacktestConfig::default().max_holdings = core_domain::DEFAULT_MAX_HOLDINGS`
- `crates/app-service/src/lib.rs`：`LIVE_MAX_HOLDINGS = core_domain::DEFAULT_MAX_HOLDINGS`，并覆盖 `focus_scenarios` 里此前漏掉的写死 `3`

**验收门（实测状态）**：
- G-P1.1 各窗口 MaxDD 均不劣于 K=3 → **四窗口全部满足**：CN 全历史 22.09 vs 27.51、CN 2020+ 23.44 vs 25.91、CN 2023+ 21.64 vs 22.61、GLOBAL 33.13 vs 35.49
- G-P1.2 Sharpe 至少两 scope 改善 → 满足（CN 0.532→0.615、GLOBAL 0.373→0.421）；CN 2020+ 与 CN 2023+ 基本持平（0.589→0.587、0.960→0.935）
- G-P1.3 `config_summary` 可区分 → 已满足（`max_holdings=4`）
- G-P1.4 60 个交易日影子运行后再固化 → **未等影子期，先落地为默认值**。理由：只有"回撤改善"这一条是四窗口一致的稳健结论，且单行可回滚；影子期改为**观察期**，观察项见下

**影子期观察项**：
- `quantity < 1` 的跳过次数（K=4 使单票预算从 1/3 降到 1/4，A 股 ETF 一手整数约束可能咬人）
- 每日 `portfolio-decision` 候选数是否真的从 3 变 4（2026-12-12 实测只有 1 个候选，因为当前处于防守态，说明短期看不到差别属正常）

**风险**：
- CN 2023+ 窗口 Sharpe 略降（0.960 → 0.935），按 RV2 预注册规则记为**非一致**而非否决——因为回撤四窗口全改善。
- K=4 的 Sharpe 峰值本身是"8 选 1"，未做 deflated Sharpe，不作为采纳依据。

**回滚**：把 `DEFAULT_MAX_HOLDINGS` 改回 3 即可，一处生效；`backtest_run` 靠 `config_summary` 区分，不动历史。

---

### P2 · 广度进回测（只打通管线，不改行为）

> **2026-12-12 决策：延后，不排期。** 理由见第 7 节决策 2/3：广度在 CN 上已被证伪为 alpha 来源，而 `StatePolicy` 当前有 91% 交易日处于防守态，再叠一层 `exposure.min(breadth)` 是给已经够保守的系统再上一把锁。本节保留作为"若将来要做"的实施细则。

**目标**：让回测能"看见"广度，但**默认行为逐位不变**。

**改动面**：
1. `BacktestConfig` 增加 `#[serde(default)] breadth_overlay: BreadthOverlay`，默认 `Off`。
2. `run_signal_backtest` 增加形参 `breadth_by_date: &BTreeMap<NaiveDate, BreadthPoint>`。
3. `core-domain::research::breadth` 落第一个纯函数（现在它是空文件）：
   ```rust
   pub struct BreadthPoint { pub breadth_pct: f64, pub delta_5d: Option<f64> }
   pub enum BreadthOverlay { Off, Monotone{..}, UShape{..}, CollapseOnly{..} }
   pub fn breadth_exposure(overlay: &BreadthOverlay, point: &BreadthPoint) -> f64;
   ```
   最终暴露 = `StatePolicy::limits().exposure.min(breadth_exposure(...))`。
4. `app-service` 新增 `fetch_environment_breadth_series(scope, from, to)`（走 `market-store`，不在 CLI 写 SQL —— Invariant-07）。
5. 顺手接线：给 `market-state-extractor::with_breadth` 补生产调用方，消灭"声明但从不填充"的断点；或者**显式删除**该字段并记录理由。二选一，不要留着悬空。

**验收门**：
- G-P2.1 `breadth_overlay=Off` 时，同一 run 的 equity curve 与改动前**逐点相等**（这是本阶段唯一硬门）
- G-P2.2 纯函数单测覆盖 U 形边界与 `delta=None`
- G-P2.3 `cargo test --workspace` 保持 **536 passed / 0 failed** 守门（v1 误写为 440，是旧基线笔误；2026-12-12 收口后实际为 **535**，因删除 3 个编码了已被否决规则的测试、新增 2 个钉住默认值的测试，见 §8）

**风险**：管线穿透 `BacktestConfig` 会影响 serde 兼容（`backtest_run.config_summary` 反序列化），用 `#[serde(default)]` 保证旧记录可读。

---

### P3 · 广度暴露映射标定（离线，不碰默认值）

> **2026-12-12 决策：延后，且结案口径已先定。** 不进入排期；若将来重启，只允许以"极低广度（`< 25`）辅助判定核心价值仓冰点"的**逆向假设 H-alt** 立项，不得重跑"跌破就减仓"的正向门。

**目标**：用 P2 的通路跑映射族，回答"到底有没有值得采纳的映射"。

**网格**：
- 映射族：`Monotone`（视频原版）/ `UShape` / `CollapseOnly` / `DeltaOnly`
- 阈值：每族 3–4 个档位（沿用 L2 门强度网格的做法，只改一处）
- 维度：CN / HK / GLOBAL × {全历史, 2023+}

**预注册验收门（必须在跑之前定死，这是防过拟合的关键）**：
- G-P3.1 MaxDD 改善 ≥ 2pp（三 scope 方向一致）
- G-P3.2 Sharpe 不劣化（允许 −0.02 容差）
- G-P3.3 CAGR 劣化 ≤ 1pp
- 三条同时满足才采纳；**任何一条只在一个 scope 成立即视为不成立**（这是 RV2 G4 的教训：CN 微门最优但 GLOBAL 为负）

**我的预判（写在这里供事后对照，避免我事后诸葛亮）**：`Monotone` 不会通过；`CollapseOnly` 有中等概率通过；`UShape` 大概率通过收益门槛但过不了"三 scope 一致"。**若全部不通过，本阶段结论就是"广度不合格控输入"，并应当把结论写进 `docs/`，避免半年后重做一遍。**

---

### P4 · 减仓/清仓语义（唯一需要 ADR 的阶段）

> **2026-12-12 决策：搁置，不启动。** 三条理由同时成立：① 打破 G3 `downgrade_never_liquidates_existing_positions` 底线；② 推翻已验证的持仓中位 76–81 天；③ 重新撞上场外基金 7 天内 1.5% 赎回费。除非将来出现"深度广度崩塌是主要回撤来源"的直接证据，否则不再讨论。

**触发条件**：仅当 P3 证明"深度广度崩塌时持有不动是主要回撤来源"才启动。

**核心矛盾**：需要的能力与现有 invariant 直接冲突——
> `downgrade_never_liquidates_existing_positions` 断言"降档不得平仓"。

**提案**：不修改该 invariant，而是**新增一个平行但互斥的执行路径** `DeRiskPolicy`：
- 语义：`StatePolicy` 管"能不能买"，`DeRiskPolicy` 管"强制减到多少"。
- 触发：必须极端（如 `breadth_pct < 20 且 delta_5d < −10 连续 2 日`），一年不超过 1–2 次。
- 默认 `Off`，`config_summary` 必须记录 `derisk=on/off:<trigger>`，否则回测不可溯源。
- 减仓方式建议**分批**（T+1 减半、T+2 再减），因为现有回测在开盘价成交，一次性清仓在 A 股跳空日不现实。

**必须付出的成本**：这个开关会同时推翻"持仓中位 76–81 天"这个已验证特性，换手率上升、7 天惩罚费重新变为问题（RV2 已测：当前 <7 天卖出仅 2–3%）。**这是唯一一个我认为"可能不值得做"的阶段**，必须先有 P3 的正面证据。

---

### P5 · 排雷掩码（低成本、低风险，可与 P2/P3 并行）

> **2026-12-12 决策：不上线。** 上线前按 G-P5.2 做的离线体检（§2.5）直接否证了它：被排掉的"高波动组"是**收益最高**的一组（`atr14/close ≥ 6%` 平均 fwd20 **+12.65%**，中位 +2.44%，胜率 56.1%），而最差的是中波动带（3–4.5%，平均 −0.13%）。高 ATR 在这个 ETF 池里是龙头/趋势代理，不是妖股代理。**唯一仍站得住的用法是把高 ATR 当"波动预算"（同信号给更小仓位），不当"入场否决"**，且需组合层面证据。

**目标**：把视频的 STEP 02 落成入场否决，而不是评分。

**改动面**：
- 在 `execution-engine` 新增 `ReasonTag::ExtremeVolatility` / `ReasonTag::GapRisk`（已有 `GapUpOverextended`、`VolumeSpike` 可复用语义，避免重复造词）。
- 判定用现成数据：`indicator_snapshot.atr14` 横截面分位 > 90%（`DailyBar`/`IndicatorSnapshot` 已有 atr14，**无需补数**）。
- 效果是 `ExecutionState::Avoid`（不进场），**不进 `final_score`**——避免污染已有的 4 策略评分体系。

**验收门**：
- G-P5.1 掩码前后 `final_score` 逐位相等（只改 state，不改分）
- G-P5.2 被否决的标的在样本内的 fwd20 分布显著劣于通过组（这是掩码是否有效的唯一判据，用 `research/signal.rs::trading_bar_forward_return` 现成函数）

**不在本阶段**：财报窗口排雷——`daily_bar` 里没有财报日历，属 RV2 L3 数据补齐范围，先挂起。

---

### P6 · 披露与 LLM 面（不写规则，只写张力）

- `llm-context/src/builder.rs:72` 的 `30 / 50 / -10 / -5` 硬编码应改为读取实际生效的 `BreadthOverlay`，否则 LLM 看到的分档与真实仓位映射不一致（这会直接违反 trust 层的一致性要求）。
- `ResearchContext.breadth` 增加"当前生效的广度覆盖是什么"这一事实字段（**不是**建议，不是仓位数字），让 LLM 能解释"为什么今天没买"。
- `prompts.toml` 只允许加"广度与动量背离时应指出张力"这类视角指令，**不得**出现 20/40/55 这类数字（ADR-106）。

---

### P7 · 验证协议补强（跨阶段，可后置）

现有 `sharpe` 是无风险利率 0、日频年化；`max_drawdown` 基于含空仓的 equity 序列，跨 K 可比。缺三样：
1. **多重检验惩罚**：本次 K 网格 8 次、P3 映射族 ≥ 12 次，必须报 deflated Sharpe，否则 0.615 只是"8 选 1 的最大值"。
2. **重叠窗口修正**：2.1/2.2 的 fwd20 样本重叠（n=1663 但有效 n≈83），当前表格的 n 会误导，后续一律标注有效样本量。
3. **现金收益**：空仓期按 0 计。A 股货币基金/逆回购约 1.5–2%，10 年跨度不可忽略，会让所有"低暴露变体"被系统性低估。

---

## 5. 5 个决策（已于 2026-12-12 全部拍板）

| # | 决策 | 裁定 | 落地动作 |
|---|---|---|---|
| 1 | 是否先做 P1（K=4） | **做** | 已落地，见 §8；先补跑了 `--from 2020-01-01` 窗口确认方向（§2.4） |
| 2 | 接受"广度不是 alpha 来源" | **完全接受**，不在被证伪方向上继续调参 | 不排期任何广度门实现 |
| 3 | P3 全不通过则结案 | **接受，且 P2/P3 整体降级延后** | 结案口径已写进 P2/P3 标题块；未来只允许以逆向假设 H-alt（`< 25` 冰点）重启 |
| 4 | 是否启动 P4（清仓语义） | **坚决不做，搁置** | 理由三连：破 G3 底线 / 推翻 76–81 天持仓中位 / 撞 7 天 1.5% 赎回费 |
| 5 | `BreadthObservation` 补生产者还是删除 | **显式删除**，只保留 `app-service::breadth` 唯一真源 | 已删除，并顺手清掉 `builder.rs` 硬编码阈值与 `StatePolicy::default()` 残余漂移，见 §8 |

**关于 P5 的修正**：v1 把 P5 列为"低成本、高确定性"，并要求"先离线验 G-P5.2 再上线"。离线验完结论是**不通过**（§2.5），因此 P5 不上线。这一条是拍板时双方都预期"直接做"的项，被自己的验收门拦下来了——这正是预注册验收门的价值。

---

## 6. 动过的东西（如实披露）

### 6.1 v1（2026-12-12 上午 · 只读 + 追加）

- 新建本文件。**未修改任何源码、配置或默认值。**
- 向 `quant.backtest_run` 写入 **6 条** 回测记录：`max_holdings = 2/1/4/6/8`（CN 全历史）、`K=3,4`（CN 2023+）、`K=3,4`（GLOBAL 全历史）。均为 append-only，未修改或删除任何既有记录；用 `config_summary` 里的 `max_holdings=` 区分，或按 `run_id` 前缀 `bt-20261212` 过滤。

### 6.2 v2（2026-12-12 下午 · 收口动工）

**源码改动（10 个文件，+97 / −89）**

| 文件 | 改动 |
|---|---|
| `crates/core-domain/src/state_policy.rs` | 新增 `pub const DEFAULT_MAX_HOLDINGS: usize = 4`（附四窗口证据注释）、`pub const LIVE_POLICY_ENV`、`StatePolicy::live()`；新增 2 个钉住默认值的测试 |
| `crates/core-domain/src/lib.rs` | 导出上述常量；`StrategyState::recommended_position_pct` 改用 `StatePolicy::live()` |
| `crates/backtest-engine/src/lib.rs` | `BacktestConfig::default().max_holdings` → `core_domain::DEFAULT_MAX_HOLDINGS`；同步更新 `config_summary` 断言到 `max_holdings=4` |
| `apps/cli/src/main.rs` | `run-backtest --max-holdings` 默认值 → `core_domain::DEFAULT_MAX_HOLDINGS` |
| `crates/app-service/src/lib.rs` | `LIVE_MAX_HOLDINGS` → `DEFAULT_MAX_HOLDINGS`；`analyze_preclose` / `focus_scenarios` / `refresh_backtests_for_standard_scopes` 三处 `StatePolicy::default()` → `StatePolicy::live()`，`focus_scenarios` 里写死的 `3` 一并收敛；删除 `generate_recommendation` 的 3 个测试 |
| `crates/app-service/src/llm.rs` | **删除** `generate_recommendation()`——它是全代码库唯一把"广度 < 20 → exit / < 30 → reduce_exposure"写成可执行返回值的地方，与 G3 无清仓路径、与 §2.1 的实测（`< 25` 档最好）双向冲突；属 `#[allow(dead_code)]` 且只被测试调用 |
| `crates/llm-context/src/builder.rs` | `build_breadth_context` 的 `30/50/-10/-5` 提为具名 const，并加注释说明"叙述性描述符，不驱动暴露，禁止在此加仓位指令" |
| `crates/market-state-extractor/src/lib.rs` | **删除** `BreadthObservation` 结构体、`MarketStateObservation.breadth` 字段、`with_breadth()` 注入方法、对应测试断言 |
| `crates/gt-regime-generator/src/lib.rs` | 同步删除测试构造里的 `breadth: None` |
| `crates/macro-engine/src/lib.rs` | 测试断言里的 `StatePolicy::default()` → `live()` |

**验证**

- `cargo build --release` 通过。
- `cargo test --workspace`：**535 passed / 0 failed**（基线 536 − 删 3 + 增 2）。
- `quant-cli run-backtest --scope cn --from 2020-01-01`（不传 `--max-holdings`）实跑 143 笔 / MDD 23.44%，确认默认值已生效为 K=4。
- `quant-cli portfolio-decision --scope cn` 实跑正常（2026-12-12：1 个候选，MAINTAIN）。

**副作用**

- 向 `quant.backtest_run` 再追加 1 条记录（`--from 2020-01-01` × 无显式 `--max-holdings`，K=4）。append-only。
- 重写 `reports/execution-samples/2026-12-12.json`（`portfolio-decision` 的常规样本输出）。

**未做**

- 未改 `StatePolicy` 的任何映射数值（T2 的 1/2/3/4 与 25/50/85/100/55 全部原样）。
- 未动 `config/` 下任何文件。
- 未提交 git commit。

---

## 7. 结论与冻结范围

**已采纳（唯一确定性收益）**：`DEFAULT_MAX_HOLDINGS = 4`。依据是"四个窗口回撤全部改善"这一条稳健结论，而不是 K=4 的 Sharpe 峰值（8 次试验取最大，属噪声，需 deflated Sharpe 才能定论）。

**已证伪，不再投入**：
1. 单调广度门（正/反两个方向都不成立）；
2. "只买最强 2 只"（方向相反，K≤2 明确有害）；
3. ATR 极端波动排雷掩码（高波动组收益最好）；
4. 清仓/强平语义（无实现路径，且与已验证的持有期特征冲突）。

**冻结到什么时候**：先按极简节奏跑通实盘——2026-12-14（周一）14:35 的步长锁 + 盘中触发器是第一天真实使用。在攒够实盘体感、修完 37 条未复权跳变之前，**不新增策略模块**，不再讨论 P2/P3/P4。

**重启条件（写死，避免半年后重来）**：只有在"核心价值仓冰点温度计"立项时才重启广度研究，且只能测 H-alt（`breadth_pct < 25` 作为**逆向买点**辅助估值分位），不得重跑正向减仓门。

---

## 附：为什么"两年 2 只票 + 广度择时"能在美股做出 101 倍，但在你这套系统上不会

三条独立原因，任一条都足以致命：

1. **标的池不同**。美股百强的成分是"今天还活着且最大"，即幸存者池；A 股/港股的 ETF+指数池是**先验给定**的，不存在事后选池红利。这一项就解释了绝大部分差距。
2. **集中度的方向不同**。美股 2023–2026 是极窄的龙头行情（NVDA/AVGO 等），K=2 恰好押中；A 股是轮动+反转主导，2.6 显示 K=2 是劣化。**同一个参数在两个市场符号相反**，这正是"策略不可跨市场移植"的典型样本。
3. **门的作用不同**。美股的广度崩塌通常领先指数 2–4 周（2022 年 1 月、2020 年 2 月），广度门因此能"躲"；A 股 2020–2026 的下跌多为政策/流动性驱动的**跳空式**，广度崩塌与指数下跌几乎同日发生，门只能在事后确认（2.1 的 <25 档为正收益即是证据：跌完就反弹）。

第 3 条如果成立，意味着**在 A 股做"广度门 + 清仓"的最优解是反过来的：广度极低时才是买点**。这值得在 P3 里作为独立假设 H-alt 一并检验，而不是当作败方。

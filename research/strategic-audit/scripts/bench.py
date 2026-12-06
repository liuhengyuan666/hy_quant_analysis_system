import urllib.request, urllib.parse, math, datetime, json, sys

CH = "http://127.0.0.1:18123/?user=quant_user&password=quant_pass&database=quant"

def q(sql):
    req = urllib.request.Request(CH, data=sql.encode("utf-8"), method="POST")
    with urllib.request.urlopen(req, timeout=120) as r:
        txt = r.read().decode("utf-8", "replace")
    out = []
    for line in txt.strip().split("\n"):
        if not line.strip():
            continue
        out.append(line.split("\t"))
    return out

def bars(symbol):
    rows = q(f"SELECT date, close FROM quant.daily_bar WHERE symbol='{symbol}' AND close > 0 ORDER BY date FORMAT TSV")
    d = []
    for r in rows:
        try:
            d.append((datetime.date.fromisoformat(r[0]), float(r[1])))
        except Exception:
            pass
    return d

def equity(run_id):
    rows = q(f"SELECT date, equity FROM quant.backtest_equity_curve WHERE run_id='{run_id}' ORDER BY date FORMAT TSV")
    return [(datetime.date.fromisoformat(r[0]), float(r[1])) for r in rows]

def series_from_levels(levels):
    return levels

def metrics(name, levels, rf_annual=0.0, switches=None):
    if len(levels) < 30:
        return None
    rets = []
    for i in range(1, len(levels)):
        if levels[i-1] > 0:
            rets.append(levels[i]/levels[i-1] - 1)
    n = len(rets)
    years = n / 252.0
    total = levels[-1]/levels[0]
    cagr = total ** (1/years) - 1 if years > 0 else 0
    # max drawdown
    peak = levels[0]; mdd = 0
    for v in levels:
        peak = max(peak, v)
        mdd = min(mdd, v/peak - 1)
    mu = sum(rets)/n
    sd = math.sqrt(sum((x-mu)**2 for x in rets)/(n-1)) if n > 1 else 0
    rf_d = rf_annual/252.0
    sharpe = ((mu - rf_d)/sd*math.sqrt(252)) if sd > 0 else 0
    calmar = cagr/abs(mdd) if mdd < 0 else 0
    return dict(name=name, cagr=cagr, mdd=mdd, sharpe=sharpe, calmar=calmar,
                years=years, switches=switches, n=n)

def fmt(m):
    if not m: return "n/a"
    sw = "" if m["switches"] is None else f" {m['switches']:>4.0f}"
    return f"{m['name']:<34} {m['cagr']*100:>7.2f}% {m['mdd']*100:>8.2f}% {m['sharpe']:>7.3f} {m['calmar']:>6.2f} {sw:>5}"

def ma_timing(b, win, cost=0.0015):
    closes = [c for _, c in b]
    pos = 0.0; lev = [1.0]; sw = 0
    for i in range(1, len(b)):
        if i >= win:
            ma = sum(closes[i-win:i])/win
            want = 1.0 if closes[i] > ma else 0.0
        else:
            want = 0.0
        # execute next bar: approximate by using previous position return then switch cost
        r = closes[i]/closes[i-1] - 1 if closes[i-1] > 0 else 0
        pnl = pos * r
        if want != pos:
            pnl -= cost
            pos = want; sw += 1
        lev.append(lev[-1]*(1+pnl))
    return lev, sw

def cash_series(dates, annual=0.018):
    lv = [1.0]
    for i in range(1, len(dates)):
        lv.append(lv[-1]*(1+annual/252))
    return lv

def rebalance_two(dates, a, c, w=0.5, cost=0.0015):
    # monthly rebalance, a = risky closes, c = cash levels
    lev = [1.0]; va = w; vc = 1-w; sw = 0
    prev_m = dates[0].month
    for i in range(1, len(dates)):
        ra = a[i]/a[i-1]-1; rc = c[i]/c[i-1]-1
        va *= (1+ra); vc *= (1+rc)
        tot = va+vc
        if dates[i].month != prev_m:
            # rebalance
            cost_frac = abs(va/tot - w) * cost * 2
            tot *= (1-cost_frac); sw += 1
            va = tot*w; vc = tot*(1-w)
            prev_m = dates[i].month
        lev.append(tot)
    return lev, sw

def momentum_rotation(dates, price_map, cost=0.0015):
    # monthly, 12-1 momentum, hold best if >0 else cash
    lev = [1.0]; cur = "CASH"; sw = 0
    prev_m = dates[0].month
    monthly_idx = []
    for i in range(1, len(dates)):
        r = 0.0
        if cur == "CASH":
            r = 0.018/252
        else:
            p = price_map[cur]
            r = p[i]/p[i-1]-1 if p[i-1] > 0 else 0
        lev.append(lev[-1]*(1+r))
        if dates[i].month != prev_m:
            best = "CASH"; bestv = 0.0
            for sym, p in price_map.items():
                if i >= 252 and p[i-1] > 0 and p[i-252] > 0:
                    m = p[i-1]/p[i-252]-1
                    if m > bestv:
                        bestv = m; best = sym
            if best != cur:
                lev[-1] *= (1-cost); sw += 1; cur = best
            prev_m = dates[i].month
    return lev, sw

run_id = "bt-20261204163745"
eq = equity(run_id)
d300 = bars("000300")
d905 = bars("000905")
d922 = bars("000922")
dgold = bars("518880")

print("data spans:")
for nm, b in [("000300", d300), ("000905", d905), ("000922", d922), ("518880", dgold), ("system", eq)]:
    print(f"  {nm:<8} {len(b):>5} rows  {b[0][0]} .. {b[-1][0]}")

def run_window(start, end, label):
    print(f"\n=== {label} ({start} .. {end}) ===")
    print(f"{'strategy':<34} {'CAGR':>8} {'MaxDD':>9} {'Sharpe':>7} {'Calmar':>6} {'sw':>5}")
    e = [(d, v) for d, v in eq if start <= d <= end]
    print(fmt(metrics("A. 系统 SIGNAL_PORTFOLIO_V1 (CN)", [v for _, v in e])))
    b = [(d, c) for d, c in d300 if start <= d <= end]
    print(fmt(metrics("B. 沪深300 买入持有", [c for _, c in b])))
    lv, sw = ma_timing(b, 60)
    print(fmt(metrics("C. 沪深300 MA60 择时", lv, switches=sw)))
    lv, sw = ma_timing(b, 120)
    print(fmt(metrics("D. 沪深300 MA120 择时", lv, switches=sw)))
    dates = [d for d, _ in b]
    cash = cash_series(dates)
    lv, sw = rebalance_two(dates, [c for _, c in b], cash, 0.5)
    print(fmt(metrics("E. 50/50 沪深300+现金 月度再平衡", lv, switches=sw)))
    # momentum 300 + 922
    p300 = [c for _, c in b]
    m922 = dict(d922)
    p922 = [m922.get(d) for d, _ in b]
    if all(x is not None for x in p922):
        lv, sw = momentum_rotation(dates, {"000300": p300, "000922": p922})
        print(fmt(metrics("F. 月频动量轮动 300/红利", lv, switches=sw)))
    if start <= dgold[0][0]:
        print("  (518880 黄金 ETF 自 2024-01 起，全程对比不成立)")

run_window(__import__("datetime").date(2017,1,3), __import__("datetime").date(2026,12,4), "全历史")
run_window(__import__("datetime").date(2017,1,3), __import__("datetime").date(2021,12,31), "2017-2021（edge 来源）")
run_window(__import__("datetime").date(2022,1,1), __import__("datetime").date(2026,12,4), "样本外近似 2022+")
run_window(__import__("datetime").date(2024,1,2), __import__("datetime").date(2026,12,4), "黄金可测窗口")

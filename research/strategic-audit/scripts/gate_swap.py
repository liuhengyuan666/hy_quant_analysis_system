import urllib.request, math, datetime
CH="http://127.0.0.1:18123/?user=quant_user&password=quant_pass&database=quant"
def q(s):
    r=urllib.request.Request(CH,data=s.encode(),method="POST")
    return [l.split("\t") for l in urllib.request.urlopen(r,timeout=120).read().decode().strip().split("\n") if l.strip()]
eq={r[0]:float(r[1]) for r in q("SELECT date,equity FROM quant.backtest_equity_curve WHERE run_id='bt-20261204163745' ORDER BY date FORMAT TSV")}
px={r[0]:float(r[1]) for r in q("SELECT date,close FROM quant.daily_bar WHERE symbol='000300' ORDER BY date FORMAT TSV")}
def met(n,lv,sw=None):
    rets=[lv[i]/lv[i-1]-1 for i in range(1,len(lv))]; yrs=len(rets)/252
    cagr=(lv[-1]/lv[0])**(1/yrs)-1
    pk=lv[0];mdd=0
    for v in lv: pk=max(pk,v); mdd=min(mdd,v/pk-1)
    mu=sum(rets)/len(rets); sd=math.sqrt(sum((x-mu)**2 for x in rets)/(len(rets)-1))
    print(f"{n:<42}{cagr*100:>7.2f}%{mdd*100:>9.2f}%{(mu/sd*math.sqrt(252)):>8.3f}{('' if sw is None else f'{sw:>5.0f}')}")
def run(start,end,win):
    dates=[d for d in sorted(eq) if start<=d<=end and d in px]
    print(f"\n=== {win} ({dates[0]}..{dates[-1]}) ===")
    met("A 系统原样", [eq[d]/eq[dates[0]] for d in dates])
    # gate: long when 300 close > MA60, applied to system returns
    for w in (60,120):
        pos=0; lv=[1.0]; sw=0; prev=None
        for i in range(1,len(dates)):
            d=dates[i]
            r=eq[d]/eq[dates[i-1]]-1
            ma=sum(px[x] for x in dates[max(0,i-w):i])/max(1,len(dates[max(0,i-w):i]))
            want=1 if px[d]>ma else 0
            pnl=pos*r
            if want!=pos: pnl-=0.0015; sw+=1; pos=want
            lv.append(lv[-1]*(1+pnl))
        met(f"C 系统组合 + MA{w} 门（保留选股）", lv, sw)
run("2017-01-03","2026-12-04","全历史")
run("2022-01-01","2026-12-04","2022+")
run("2023-01-03","2026-12-04","2023+")

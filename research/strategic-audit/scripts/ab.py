import urllib.request, math
CH="http://127.0.0.1:18123/?user=quant_user&password=quant_pass&database=quant"
def q(s):
    r=urllib.request.Request(CH,data=s.encode(),method="POST")
    return [l.split("\t") for l in urllib.request.urlopen(r,timeout=120).read().decode().strip().split("\n") if l.strip()]
def eq(rid):
    return [(r[0],float(r[1])) for r in q(f"SELECT date,equity FROM quant.backtest_equity_curve WHERE run_id='{rid}' ORDER BY date FORMAT TSV")]
def met(n,rows):
    lv=[v for _,v in rows]; rets=[lv[i]/lv[i-1]-1 for i in range(1,len(lv))]
    yrs=len(rets)/252; cagr=(lv[-1]/lv[0])**(1/yrs)-1
    pk=lv[0];mdd=0
    for v in lv: pk=max(pk,v);mdd=min(mdd,v/pk-1)
    mu=sum(rets)/len(rets);sd=math.sqrt(sum((x-mu)**2 for x in rets)/(len(rets)-1))
    print(f"{n:<44}{cagr*100:>7.2f}%{mdd*100:>9.2f}%{(mu/sd*math.sqrt(252)):>8.3f}")
A=eq("bt-20261204163745"); B=eq("bt-20261204194234")
for start,label in [("2017-01-03","全历史"),("2023-01-03","2023+（状态存在期）")]:
    a=[(d,v) for d,v in A if d>=start]; b=[(d,v) for d,v in B if d>=start]
    print(f"\n=== {label}（{start} 起，A/B 同窗口） ===")
    met("A 无状态门（use_strategy_state=false）", a)
    met("B 有状态门（--use-state-sizing）", b)
    print(f"{'':<44}{'CAGR':>8}{'MaxDD':>10}{'Sharpe':>9}")

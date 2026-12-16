import urllib.request, math, datetime
CH="http://127.0.0.1:18123/?user=quant_user&password=quant_pass&database=quant"
def q(s):
    r=urllib.request.Request(CH,data=s.encode(),method="POST")
    return [l.split("\t") for l in urllib.request.urlopen(r,timeout=120).read().decode().strip().split("\n") if l.strip()]
def bars(sym):
    return [(datetime.date.fromisoformat(r[0]),float(r[1])) for r in q(f"SELECT date,close FROM quant.daily_bar WHERE symbol='{sym}' AND close>0 ORDER BY date FORMAT TSV")]
def eq(rid):
    return [(datetime.date.fromisoformat(r[0]),float(r[1])) for r in q(f"SELECT date,equity FROM quant.backtest_equity_curve WHERE run_id='{rid}' ORDER BY date FORMAT TSV")]
def met(n,lv,sw=None,rf=0.0):
    rets=[lv[i]/lv[i-1]-1 for i in range(1,len(lv)) if lv[i-1]>0]
    yrs=len(rets)/252; cagr=(lv[-1]/lv[0])**(1/yrs)-1
    pk=lv[0];mdd=0
    for v in lv: pk=max(pk,v); mdd=min(mdd,v/pk-1)
    mu=sum(rets)/len(rets); sd=math.sqrt(sum((x-mu)**2 for x in rets)/(len(rets)-1))
    print(f"{n:<30}{cagr*100:>7.2f}%{mdd*100:>9.2f}%{((mu-rf/252)/sd*math.sqrt(252)):>8.3f}{('' if sw is None else f'{sw:>6.0f}')}")
S="bt-20261204163745"; e=eq(S); a=bars("000300"); g=dict(bars("518880")); h=dict(bars("000922"))
dates=[d for d,_ in a if datetime.date(2024,1,2)<=d<=datetime.date(2026,7,17)]
p300={d:c for d,c in a}
e300=[p300[d] for d in dates]; eg=[g.get(d) for d in dates]; eh=[h.get(d) for d in dates]
sysv=[v for d,v in e if d in set(dates)]
print(f"\n=== 黄金可测窗口 2024-01-02 .. 2026-07-17 ({len(dates)} bars) ===")
print(f"{'strategy':<30}{'CAGR':>8}{'MaxDD':>10}{'Sharpe':>8}{'sw':>6}")
met("A. 系统", [v/sysv[0] for v in sysv])
met("B. 沪深300 100%", e300)
# 80/20 monthly
def reb(ds,rs,gr,w=0.8,cost=0.0005):
    lv=[1.0];va=w;vc=1-w;pm=ds[0].month
    for i in range(1,len(ds)):
        va*=(1+rs[i]/rs[i-1]-1);vc*=(1+(gr[i]/gr[i-1]-1 if gr[i] and gr[i-1] else 0));t=va+vc
        if ds[i].month!=pm:
            t*=(1-abs(va/t-w)*cost*2);va=t*w;vc=t*(1-w);pm=ds[i].month
        lv.append(t)
    return lv
if all(x is not None for x in eg):
    met("C. 80/20 300+黄金 月度再平衡", reb(dates,e300,eg,0.8))
    met("C2. 60/40 300+黄金 月度再平衡", reb(dates,e300,eg,0.6))
    # 3 asset momentum
    lv=[1.0];cur="CASH";sw=0;pm=dates[0].month
    for i in range(1,len(dates)):
        if cur=="CASH": r=0.018/252
        elif cur=="300": r=e300[i]/e300[i-1]-1
        elif cur=="GOLD": r=eg[i]/eg[i-1]-1
        else: r=eh[i]/eh[i-1]-1
        lv.append(lv[-1]*(1+r))
        if dates[i].month!=pm:
            best="CASH";bv=0.0
            if i>=252 and e300[i-1]>e300[i-252]: bv=e300[i-1]/e300[i-252]-1; best="300"
            if i>=252 and eg[i-252] and eg[i-1]/eg[i-252]-1>bv: bv=eg[i-1]/eg[i-252]-1; best="GOLD"
            if i>=252 and eh[i-252] and eh[i-1]/eh[i-252]-1>bv: bv=eh[i-1]/eh[i-252]-1; best="DIV"
            if best!=cur: lv[-1]*=0.9995; sw+=1; cur=best
            pm=dates[i].month
    met("D. 月频动量 300/红利/黄金", lv, sw)
else: print("  (黄金含缺口，跳过)")

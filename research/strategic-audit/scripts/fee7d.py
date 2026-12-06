import urllib.request, math, datetime
CH="http://127.0.0.1:18123/?user=quant_user&password=quant_pass&database=quant"
def q(s):
    r=urllib.request.Request(CH,data=s.encode(),method="POST")
    return [l.split("\t") for l in urllib.request.urlopen(r,timeout=120).read().decode().strip().split("\n") if l.strip()]
def eq(rid):
    return [(r[0],float(r[1])) for r in q(f"SELECT date,equity FROM quant.backtest_equity_curve WHERE run_id='{rid}' ORDER BY date FORMAT TSV")]
def trades(rid):
    rows=q(f"SELECT trade_date,symbol,action,price,quantity FROM quant.backtest_trade WHERE run_id='{rid}' ORDER BY trade_date, symbol FORMAT TSV")
    return [(r[0],r[1],r[2],float(r[3]),float(r[4])) for r in rows]
def stats(name,eqd,pen_by_date=None):
    lv=[v for _,v in eqd]; d=[x for x,_ in eqd]
    pen=pen_by_date or {}
    rets=[]
    for i in range(1,len(lv)):
        r=lv[i]/lv[i-1]-1
        p=pen.get(d[i],0.0)
        if p: r-=p/lv[i-1]
        rets.append(r)
    # rebuild adjusted equity
    adj=[lv[0]]
    for r in rets: adj.append(adj[-1]*(1+r))
    yrs=len(rets)/252; cagr=(adj[-1]/adj[0])**(1/yrs)-1
    pk=adj[0];mdd=0
    for v in adj: pk=max(pk,v);mdd=min(mdd,v/pk-1)
    mu=sum(rets)/len(rets);sd=math.sqrt(sum((x-mu)**2 for x in rets)/(len(rets)-1))
    print(f"  {name:<22}{cagr*100:>7.2f}%{mdd*100:>9.2f}%{(mu/sd*math.sqrt(252)):>8.3f}")
    return cagr
def fee7(name,rid):
    tr=trades(rid); pos={}; sells=0; short=0; short_val=0.0; tot_val=0.0
    holds=[]; pen={}
    for d,sym,act,px,qty in tr:
        if act=="BUY":
            pos.setdefault(sym,[]).append([qty,datetime.date.fromisoformat(d)])
        else:
            sells+=1; need=qty
            while need>1e-9 and pos.get(sym):
                lot=pos[sym][0]; take=min(need,lot[0])
                hd=(datetime.date.fromisoformat(d)-lot[1]).days
                val=take*px
                tot_val+=val; holds.append(hd)
                if hd<7:
                    short+=1 if take>=lot[0]-1e-9 else 0
                    short_val+=val
                    pen[d]=pen.get(d,0.0)+0.015*val
                lot[0]-=take; need-=take
                if lot[0]<=1e-9: pos[sym].pop(0)
    holds.sort()
    med=holds[len(holds)//2] if holds else 0
    p25=holds[len(holds)//4] if holds else 0
    print(f"\n{name}：卖出 {sells} 笔，匹配 {len(holds)} 笔持仓")
    print(f"  持仓天数 中位 {med} 天 / P25 {p25} 天 / 最短 {holds[0] if holds else 0} 天 / 最长 {holds[-1] if holds else 0} 天")
    print(f"  <7 自然日卖出：{short} 笔（占卖出 {short/sells*100:.1f}%），金额占比 {short_val/tot_val*100:.1f}%")
    print(f"  惩罚性赎回费合计 {sum(pen.values()):,.0f}（按 1.5% 计），影响:")
    stats("扣费前",eq(rid))
    stats("扣 1.5% 后",eq(rid),pen)
runs={"T1 无门":"bt-20261204163745","T2a 微门":"bt-20261204194506","T2 弱门":"bt-20261204194414"}
for k,v in runs.items(): fee7(k,v)
print("\n=== CN 逐年收益 ===")
print(f"{'year':<6}"+"".join(f"{k:>12}" for k in runs))
for y in (2023,2024,2025,2026):
    line=f"{y:<6}"
    for v in runs.values():
        e=[(d,x) for d,x in eq(v) if d.startswith(str(y))]
        line+=f"{((e[-1][1]/e[0][1]-1)*100 if e else 0):>11.2f}%"
    print(line)

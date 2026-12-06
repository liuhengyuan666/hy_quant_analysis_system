import urllib.request, math, datetime
CH="http://127.0.0.1:18123/?user=quant_user&password=quant_pass&database=quant"
def q(s):
    r=urllib.request.Request(CH,data=s.encode(),method="POST")
    return [l.split("\t") for l in urllib.request.urlopen(r,timeout=120).read().decode().strip().split("\n") if l.strip()]
st={r[0]:r[1] for r in q("SELECT date,state FROM quant.strategy_state WHERE scope='CN' ORDER BY date FORMAT TSV")}
px=[(r[0],float(r[1])) for r in q("SELECT date,close FROM quant.daily_bar WHERE symbol='000300' AND date>='2022-11-01' ORDER BY date FORMAT TSV")]
eq={r[0]:float(r[1]) for r in q("SELECT date,equity FROM quant.backtest_equity_curve WHERE run_id='bt-20261204163745' ORDER BY date FORMAT TSV")}
POS={"NO_TRADE":0.0,"LEFT_PROBE":20.0,"CONFIRM_ADD":60.0,"FULL_TREND":100.0,"DE_RISK":30.0}
def met(n,lv,sw):
    rets=[lv[i]/lv[i-1]-1 for i in range(1,len(lv))]; yrs=len(rets)/252
    cagr=(lv[-1]/lv[0])**(1/yrs)-1
    pk=lv[0];mdd=0
    for v in lv: pk=max(pk,v); mdd=min(mdd,v/pk-1)
    mu=sum(rets)/len(rets); sd=math.sqrt(sum((x-mu)**2 for x in rets)/(len(rets)-1))
    print(f"{n:<40}{cagr*100:>7.2f}%{mdd*100:>9.2f}%{(mu/sd*math.sqrt(252)):>8.3f}{("" if sw is None else f"{sw:>6.0f}")}")
dates=[d for d,_ in px if d>='2023-01-03']; closes=[c for d,c in px if d>='2023-01-03']
print(f"window {dates[0]} .. {dates[-1]} bars={len(dates)}")
# system same window
sv=[eq[d] for d in dates if d in eq]
met("A 系统实际组合 (同窗口)", [v/sv[0] for v in sv], None)
def overlay(n, tgtfn, buf=0.0, confirm=1, cost=0.0015):
    pos=0.0; lv=[1.0]; sw=0; cand=None; cnt=0
    for i in range(1,len(dates)):
        r=closes[i]/closes[i-1]-1; pnl=pos/100.0*r
        t=tgtfn(i)
        if t is None: t=pos
        if abs(t-pos)>=buf and buf>0:
            if cand is not None and abs(cand-t)<1e-9: cnt+=1
            else: cand=t; cnt=1
            if cnt>=confirm:
                if abs(cand-pos)>1e-9:
                    pnl-=cost*abs(cand-pos)/100.0; pos=cand; sw+=1
                cand=None; cnt=0
        elif abs(t-pos)>1e-9:
            pnl-=cost*abs(t-pos)/100.0; pos=t; sw+=1; cand=None; cnt=0
        lv.append(lv[-1]*(1+pnl))
    met(n,lv,sw)
raw=lambda i:(POS.get(st.get(dates[i]),0.0) if st.get(dates[i]) else None)
ma60=lambda i:(100.0 if i>=60 and closes[i]>sum(closes[i-60:i])/60 else 0.0)
overlay("S1 状态机直接叠加", raw)
overlay("S2 状态机 +10pp 缓冲", raw, buf=10.0)
overlay("S3 状态机 +10pp +2日确认", raw, buf=10.0, confirm=2)
overlay("S4 状态机 +20pp +3日确认", raw, buf=20.0, confirm=3)
overlay("B2 MA60 择时", ma60)
overlay("B1 买入持有", lambda i:100.0)

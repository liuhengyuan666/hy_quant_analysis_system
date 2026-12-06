import urllib.request, math, datetime
CH="http://127.0.0.1:18123/?user=quant_user&password=quant_pass&database=quant"
def q(s):
    r=urllib.request.Request(CH,data=s.encode(),method="POST")
    return [l.split("\t") for l in urllib.request.urlopen(r,timeout=120).read().decode().strip().split("\n") if l.strip()]
st={r[0]:r[1] for r in q("SELECT date,state FROM quant.strategy_state WHERE scope='CN' ORDER BY date FORMAT TSV")}
px=[(r[0],float(r[1])) for r in q("SELECT date,close FROM quant.daily_bar WHERE symbol='000300' AND date>='2022-12-01' ORDER BY date FORMAT TSV")]
POS={"NO_TRADE":0.0,"LEFT_PROBE":20.0,"CONFIRM_ADD":60.0,"FULL_TREND":100.0,"DE_RISK":30.0}
def metrics(n,lv,sw):
    rets=[lv[i]/lv[i-1]-1 for i in range(1,len(lv))]
    yrs=len(rets)/252; cagr=(lv[-1]/lv[0])**(1/yrs)-1
    pk=lv[0];mdd=0
    for v in lv: pk=max(pk,v); mdd=min(mdd,v/pk-1)
    mu=sum(rets)/len(rets); sd=math.sqrt(sum((x-mu)**2 for x in rets)/(len(rets)-1))
    print(f"{n:<38}{cagr*100:>7.2f}%{mdd*100:>9.2f}%{(mu/sd*math.sqrt(252)):>8.3f}{sw:>6.0f}")
dates=[d for d,_ in px]; closes=[c for _,c in px]
print(f"window {dates[0]} .. {dates[-1]}  bars={len(dates)}  (state 仅 2023+ 存在)")
def overlay(name, target_fn, cost=0.0015, smooth=None):
    pos=0.0; lv=[1.0]; sw=0; pend=None; pend_n=0
    for i in range(1,len(dates)):
        r=closes[i]/closes[i-1]-1
        pnl=pos/100.0*r
        tgt=target_fn(i)
        if smooth and tgt is not None:
            if abs(tgt-pos)>=smooth:
                if pend is None or abs(pend-tgt)>1e-9: pend=tgt; pend_n=1
                else:
                    pend_n+=1
                    if pend_n>=2: tgt_eff=pend; pend=None
            if pend is not None and pend_n<2: tgt_eff=pos
        if tgt is not None and abs(tgt-pos)>1e-9:
            pnl-=cost*abs(tgt-pos)/100.0; sw+=1; pos=tgt
        lv.append(lv[-1]*(1+pnl))
    metrics(name,lv,sw)
def state_raw(i):
    s=st.get(dates[i])
    return POS.get(s,0.0) if s else None
overlay("S1 状态机 0/20/60/100/30 直接叠加", state_raw)
overlay("S2 状态机 + 10pp 缓冲 + 2日确认", state_raw, smooth=10.0)
def ma60(i):
    if i<60: return 0.0
    return 100.0 if closes[i]>sum(closes[i-60:i])/60 else 0.0
overlay("B2 沪深300 MA60 择时", ma60)
def buyhold(i): return 100.0
overlay("B1 沪深300 买入持有", buyhold)

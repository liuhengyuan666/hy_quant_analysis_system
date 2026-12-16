import urllib.request, datetime
CH="http://127.0.0.1:18123/?user=quant_user&password=quant_pass&database=quant"
def q(s):
    r=urllib.request.Request(CH,data=s.encode(),method="POST")
    return [l.split("\t") for l in urllib.request.urlopen(r,timeout=120).read().decode().strip().split("\n") if l.strip()]
eq={r[0]:float(r[1]) for r in q("SELECT date,equity FROM quant.backtest_equity_curve WHERE run_id='bt-20261204163745' ORDER BY date FORMAT TSV")}
px={r[0]:float(r[1]) for r in q("SELECT date,close FROM quant.daily_bar WHERE symbol='000300' ORDER BY date FORMAT TSV")}
def monthly(series):
    out={}
    for d in sorted(series):
        if not d.startswith("2022"): continue
        m=d[:7]; out.setdefault(m,[]).append(series[d])
    return {m:v[-1]/v[0]-1 for m,v in out.items()}
es=monthly(eq); ps=monthly(px)
print(f"{'month':<9}{'系统':>9}{'300':>9}{'差':>9}")
for m in sorted(es):
    print(f"{m:<9}{es[m]*100:>8.2f}%{ps.get(m,0)*100:>8.2f}%{(es[m]-ps.get(m,0))*100:>8.2f}%")
print("\n系统 2022 年内最大回撤路径（峰值日 -> 谷底日）:")
d=[x for x in sorted(eq) if x.startswith("2022")]
pk=eq[d[0]];pkd=d[0];worst=0;wd=pd=None
for x in d:
    if eq[x]>pk: pk=eq[x];pkd=x
    dd=eq[x]/pk-1
    if dd<worst: worst=dd;wd=x;pd=pkd
print(f"  {pd} -> {wd}  {worst*100:.2f}%")

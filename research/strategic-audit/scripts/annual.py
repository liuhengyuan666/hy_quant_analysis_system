import urllib.request, datetime
CH="http://127.0.0.1:18123/?user=quant_user&password=quant_pass&database=quant"
def q(s):
    r=urllib.request.Request(CH,data=s.encode(),method="POST")
    return [l.split("\t") for l in urllib.request.urlopen(r,timeout=120).read().decode().strip().split("\n") if l.strip()]
eq={r[0]:float(r[1]) for r in q("SELECT date,equity FROM quant.backtest_equity_curve WHERE run_id='bt-20261204163745' ORDER BY date FORMAT TSV")}
px={r[0]:float(r[1]) for r in q("SELECT date,close FROM quant.daily_bar WHERE symbol='000300' ORDER BY date FORMAT TSV")}
ds=sorted(px)
def anchors(series):
    ys={}
    for d in sorted(series):
        ys.setdefault(int(d[:4]),[]).append(d)
    return {y:(v[0],v[-1]) for y,v in ys.items()}
ea=anchors(eq); pa=anchors(px)
print(f"{'year':<6}{'系统':>9}{'300B&H':>9}{'差':>9}")
for y in range(2017,2027):
    if y not in ea or y not in pa: continue
    es=eq[ea[y][1]]/eq[ea[y][0]]-1
    ps=px[pa[y][1]]/px[pa[y][0]]-1
    print(f"{y:<6}{es*100:>8.2f}%{ps*100:>8.2f}%{(es-ps)*100:>8.2f}%")

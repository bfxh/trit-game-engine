import json, os, re, colorsys
idx=json.load(open(r'D:\tmp\pvfx_index.json',encoding='utf-8'))['effects']
cache=r'D:\tmp\pvfx_src_cache'
def hex2rgb(h): h=h.lstrip('#'); return tuple(int(h[i:i+2],16)/255 for i in (0,2,4))
def rgb2hex(r,g,b): return '#%02x%02x%02x'%tuple(max(0,min(255,round(v*255))) for v in (r,g,b))
themes=[('aurora',118,1.08),('crimson',-52,1.12),('jade',72,1.08),('amethyst',205,1.1)]
cands=[]
for e in idx:
    if e.get('variants'): continue
    t=e['tiers']['lit']; px=t['width']*t['height']*t['frames']
    src=json.load(open(os.path.join(cache,e['id'].replace('/','__')+'.json'),encoding='utf-8'))
    js=src['files'][src['entry']]
    m=re.search(r'palette:\s*\[([^\]]+)\]', js)
    if not m: continue
    pal=re.findall(r'#[0-9a-fA-F]{6}', m.group(1))
    if len(pal)<2: continue
    cands.append((px,e['id'],pal))
cands.sort()
extras={}; n=0
for px,eid,pal in cands:
    if n>=160: break
    name,shift,satmul=themes[n%len(themes)]
    out=[]
    for h in pal:
        r,g,b=hex2rgb(h); hh,ll,ss=colorsys.rgb_to_hls(r,g,b)
        if ss>0.07:
            hh=(hh+shift/360.0)%1.0; ss=min(1.0,ss*satmul)
        rr,gg,bb=colorsys.hls_to_rgb(hh,ll,ss); out.append(rgb2hex(rr,gg,bb))
    extras[eid]=[{'suffix':name,'palette':out}]; n+=1
json.dump(extras,open(r'D:\tmp\pvfx_extra_variants.json','w',encoding='utf-8'),ensure_ascii=False)
print('extras',len(extras),'max px',cands[len(extras)-1][0])
for k in list(extras)[:3]: print(k,extras[k])

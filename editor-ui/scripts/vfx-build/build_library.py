import os, json, glob, struct, shutil
PACK=r'D:\tmp\vfx_pack'
PVFX_META=r'D:\tmp\pvfx_out\meta'
PVFX_PNG=r'D:\tmp\pvfx_out\png'
OUT_JSON=os.path.join(PACK,'library.json'); OUT_BIN=os.path.join(PACK,'sheets.bin')

textures=[]; tex_ids={}; bin_parts=[]; offset=0
def add_tex(tid, path, w=None, h=None, nearest=False):
    global offset
    if tid in tex_ids: return tex_ids[tid]
    b=open(path,'rb').read()
    if w is None or h is None:
        w,h=struct.unpack('>II', b[16:24]) if b[:8]==b'\x89PNG\r\n\x1a\n' else (0,0)
    idx=len(textures); tex_ids[tid]=idx
    textures.append({'id':tid,'off':offset,'len':len(b),'w':w,'h':h,'nearest':bool(nearest)})
    bin_parts.append(b); offset+=len(b)
    return idx

effects=[]
# ---- PVFX ----
jobs=json.load(open(r'D:\tmp\pvfx_jobs.json',encoding='utf-8'))
def flat(id): return ''.join(ch if (ch.isalnum() or ch in '_-') else '_' for ch in id.replace('/','__'))
pvfx_count=0
for job in jobs:
    tag=job['id']+(('__'+job['variant']) if job['variant'] else '')
    base=flat(tag)
    mp=os.path.join(PVFX_META,base+'.json'); pp=os.path.join(PVFX_PNG,base+'.png')
    if not (os.path.exists(mp) and os.path.exists(pp)): continue
    m=json.load(open(mp,encoding='utf-8'))
    w=m['width']; h=m['height']; n=m['frames']; cols=m['cols']; rows=m['rows']; dur=round(m.get('durationMs',0)/1000.0,2)
    fps=m.get('fps') or (round(1000.0/m.get('frameMs',83.0),2))
    if dur<=0: dur=round(n/max(1,fps),2)
    tid='pvfx/'+base
    add_tex(tid,pp,w*cols,h*rows,nearest=True)
    world=round(min(2.4,max(1.0,0.9+max(w,h)/80.0)),2)
    effects.append({'key':'pvfx:'+tag,'name':m['name'],'source':2,'dur':dur,'accent':m.get('accent',[200,210,240]),
        'sheet':{'tex':tid,'fw':w,'fh':h,'cols':cols,'rows':rows,'frames':n,'fps':round(float(fps),2),'loop':bool(m.get('loop')),'world':world,'add':False}})
    pvfx_count+=1
print('pvfx',pvfx_count)
# ---- Effekseer ----
ef=json.load(open(os.path.join(PACK,'effekseer.json'),encoding='utf-8'))['effects']
ef_count=0
for e in ef:
    layers=[]
    for l in e['layers']:
        tid='effekseer/'+l['tex']
        add_tex(tid,os.path.join(PACK,'tex',l['tex']),nearest=False)
        nl=dict(l); nl['tex']=tid
        layers.append(nl)
    effects.append({'key':e['key'],'name':e['name'],'source':1,'dur':e['dur'],'accent':e['accent'],'layers':layers})
    ef_count+=1
print('effekseer',ef_count)
# ---- Pixel ----
px=json.load(open(os.path.join(PACK,'pixel.json'),encoding='utf-8'))['effects']
px_count=0
for e in px:
    tid='pixel/'+e['png']
    add_tex(tid,os.path.join(PACK,'pixel',e['png']),w=e['fw']*e['cols'],h=e['fh']*e['rows'],nearest=True)
    effects.append({'key':e['key'],'name':e['name'],'source':3,'dur':e['dur'],'accent':e['accent'],
        'sheet':{'tex':tid,'fw':e['fw'],'fh':e['fh'],'cols':e['cols'],'rows':e['rows'],'frames':e['frames'],'fps':float(e['fps']),'loop':bool(e['loop']),'world':e['world'],'add':False}})
    px_count+=1
print('pixel',px_count)
lib={'version':1,'textures':textures,'effects':effects}
with open(OUT_BIN,'wb') as f:
    for p in bin_parts: f.write(p)
json.dump(lib,open(OUT_JSON,'w',encoding='utf-8'),ensure_ascii=False,separators=(',',':'))
print('TOTAL external effects',len(effects),'textures',len(textures),'bin MB',round(os.path.getsize(OUT_BIN)/1e6,2),'json MB',round(os.path.getsize(OUT_JSON)/1e6,2))
import collections
print(collections.Counter(e['source'] for e in effects))
names=collections.Counter(e['name'] for e in effects)
print('duplicate display names', sum(1 for n,c in names.items() if c>1), [n for n,c in names.items() if c>1][:12])
# validate pvfx textures actual sheet dims vs meta

import os, glob, json, hashlib, shutil
OUT=r'D:\tmp\vfx_pack'; PXD=os.path.join(OUT,'pixel'); os.makedirs(PXD,exist_ok=True)
items=[]
for root,label in [(r'D:\tmp\fpe\free_pixel_effects','fx'),(r'D:\tmp\fpl\free-pixel-loops','loop')]:
    for jf in glob.glob(os.path.join(root,'**','*.json'),recursive=True):
        try: j=json.load(open(jf,encoding='utf-8'))
        except: continue
        img=os.path.join(os.path.dirname(jf),j['image'])
        if not os.path.exists(img): print('missing',img); continue
        b=open(img,'rb').read(); h=hashlib.md5(b).hexdigest()[:10]; fn=f'px_{h}.png'; open(os.path.join(PXD,fn),'wb').write(b)
        stem=os.path.splitext(j['image'])[0]
        name=stem.replace('-',' ').replace('_',' ')
        name=name[0].upper()+name[1:]
        frames=j.get('frame_count') or len(j.get('frames',[]))
        fw=j['frame_width']; fh=j['frame_height']; fps=j.get('fps',12)
        cols=j.get('columns',frames); rows=j.get('rows',1)
        dur=round(frames/max(1,fps),2) if j.get('loop') else round(sum(fr.get('duration_ms',1000/fps) for fr in j.get('frames',[]))/1000.0,2)
        if dur<=0: dur=frames/max(1,fps)
        pal=j.get('palette') or ['#ffffff']
        def hx(s): return [int(s[1:3],16),int(s[3:5],16),int(s[5:7],16)]
        accent=hx(pal[min(len(pal)-1, max(0,len(pal)-2))])
        items.append({'key':f'pixel:{label}/{stem}','name':name,'sub':j.get('effect',''),'png':fn,'frames':frames,'cols':cols,'rows':rows,'fw':fw,'fh':fh,'fps':fps,'dur':dur,'loop':bool(j.get('loop')),'accent':accent,'bytes':len(b),'world':round(0.55+min(fw,fh)/40.0,2)})
json.dump({'effects':items},open(os.path.join(OUT,'pixel.json'),'w',encoding='utf-8'),ensure_ascii=False)
print('pixel effects',len(items),'unique png',len(set(i['png'] for i in items)),'MB',round(sum(i['bytes'] for i in items)/1e6,2))
print(items[0]); print(items[-1])

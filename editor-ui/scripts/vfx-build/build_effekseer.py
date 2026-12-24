import xml.etree.ElementTree as ET, glob, os, hashlib, json, math, collections, struct, re, sys

ROOT=r'D:\tmp\vfx_src\effekseer'
OUT=r'D:\tmp\vfx_pack'; TEXDIR=os.path.join(OUT,'tex'); os.makedirs(TEXDIR,exist_ok=True)
SKIP_PACKS={'HATO01'}  # efkefc binary / model packs not parsed

# 每层采样点数（位置 / 缩放 / 旋转 / 颜色沿寿命均匀采样，运行期线性插值）
K=12
# 稳健归一化：层范围中位数作为基准半径；超过 2.5×基准的层按比例截断，不再让单个超大层压小全屏
TRUNC_RATIO=2.5

def txt(e,*p):
    c=e
    for q in p:
        if c is None: return ''
        c=c.find(q)
    return (c.text or '').strip() if c is not None else ''
def fl(e,*p,default=0.0):
    s=txt(e,*p)
    try: return float(s)
    except: return default
def has(e,*p):
    c=e
    for q in p:
        if c is None: return False
        c=c.find(q)
    return c is not None
def fl_any(el,default=0.0):
    """<X><Center>1</Center></X> 或 <X>1</X> 两种写法都读。"""
    if el is None: return default
    s=(el.findtext('Center') or '').strip()
    if s=='': s=(el.text or '').strip()
    try: return float(s)
    except: return default
def vec_center(e,prefix,comps=('X','Y','Z'),default=0.0):
    return [fl_any(e.find(prefix+'/'+c) if e is not None else None,default) for c in comps]
def vec_fixed(e,prefix,comps=('X','Y','Z'),default=0.0):
    return [fl(e,prefix+'/'+c,default=default) for c in comps]
def smooth(u):
    u=max(0.0,min(1.0,u)); return u*u*(3.0-2.0*u)
def png_dims(b):
    if len(b)>=24 and b[:8]==b'\x89PNG\r\n\x1a\n': return struct.unpack('>II',b[16:24])
    return (256,256)

# ── FCurve（Effekseer 1.6 关键帧曲线）────────────────────────────────
def fcurve_axis(keys_el, axis):
    if keys_el is None: return None
    ax=keys_el.find(axis)
    if ax is None: return None
    out=[]
    for k in ax:
        if not k.tag.startswith('Key'): continue
        f=fl_any(k.find('Frame'),0.0); v=fl_any(k.find('Value'),0.0)
        rx=fl_any(k.find('RightX'),f); ry=fl_any(k.find('RightY'),v)
        lx=fl_any(k.find('LeftX'),f); ly=fl_any(k.find('LeftY'),v)
        out.append((f,v,lx,ly,rx,ry))
    if not out: return None
    out.sort(key=lambda t:t[0])
    return out

def eval_keys(keys,f):
    if not keys: return None
    if f<=keys[0][0]: return keys[0][1]
    if f>=keys[-1][0]: return keys[-1][1]
    lo=0
    for i in range(len(keys)-1):
        if keys[i][0]<=f<=keys[i+1][0]: lo=i; break
    f0,v0,lx0,ly0,rx0,ry0=keys[lo]; f1,v1,lx1,ly1,rx1,ry1=keys[lo+1]
    if f1-f0<1e-6: return v1
    u=(f-f0)/(f1-f0)
    # 退化成直线（控制点与端点重合）直接线性
    if abs(x0c:=rx0-f0)<1e-3 and abs(lx1-f1)<1e-3 and abs(ry0-v0)<1e-4 and abs(ly1-v1)<1e-4:
        return v0+(v1-v0)*u
    a=0.0; b=1.0; s=u
    for _ in range(16):
        s=(a+b)*0.5; m=1.0-s
        x=m*m*m*f0+3*m*m*s*rx0+3*m*s*s*lx1+s*s*s*f1
        if x<f: a=s
        else: b=s
    m=1.0-s
    return m*m*m*v0+3*m*m*s*ry0+3*m*s*s*ly1+s*s*s*v1

# ── 节点值函数：帧号 → 数值 ────────────────────────────────────────
def lerp3(a,b,u): return [a[i]+(b[i]-a[i])*u for i in range(3)]

def make_loc_fn(n,life_f):
    lv=n.find('LocationValues')
    if lv is None: return lambda f:[0.0,0.0,0.0]
    lt=(lv.findtext('Type') or '0').strip()
    kx=ky=kz=None
    keys_el=lv.find('LocationFCurve/FCurve/Keys')
    if keys_el is not None:
        kx=fcurve_axis(keys_el,'X'); ky=fcurve_axis(keys_el,'Y'); kz=fcurve_axis(keys_el,'Z')
    # 基底：缓动 / PVA / 固定
    if lv.find('Easing/Start') is not None:
        s=vec_center(lv,'Easing/Start'); e=vec_center(lv,'Easing/End')
        def base(f,s=s,e=e):
            u=smooth(f/max(life_f,1e-3)); return lerp3(s,e,u)
    elif lv.find('PVA/Location') is not None:
        p0=vec_center(lv,'PVA/Location'); v=vec_center(lv,'PVA/Velocity'); a=vec_center(lv,'PVA/Acceleration')
        def base(f,p0=p0,v=v,a=a): return [p0[i]+v[i]*f+0.5*a[i]*f*f for i in range(3)]
    elif lv.find('Fixed/Location') is not None:
        p=vec_fixed(lv,'Fixed/Location')
        def base(f,p=p): return list(p)
    else:
        def base(f): return [0.0,0.0,0.0]
    if kx is None and ky is None and kz is None: return base
    ks=[kx,ky,kz]
    def fn(f,base=base,ks=ks):
        b=base(f); out=[0.0,0.0,0.0]
        for i in range(3):
            v=eval_keys(ks[i],f) if ks[i] else None
            out[i]=b[i] if v is None else v
        return out
    return fn

def make_scl_fn(n,life_f):
    sv=n.find('ScalingValues')
    if sv is None: return lambda f:[1.0,1.0]
    st=(sv.findtext('Type') or '0').strip()
    kx=ky=None
    keys_el=sv.find('FCurve/FCurve/Keys')
    if keys_el is not None:
        kx=fcurve_axis(keys_el,'X'); ky=fcurve_axis(keys_el,'Y')
    se=sv.find('SingleEasing')
    pva=sv.find('PVA/Scale')
    sipva=sv.find('SinglePVA/Scale')
    if se is not None:
        a=fl_any(se.find('Start/Center') if se.find('Start') is not None else None,1.0) if se.find('Start/Center') is not None else fl_any(se.find('Start'),1.0)
        b=fl_any(se.find('End/Center') if se.find('End') is not None else None,1.0) if se.find('End/Center') is not None else fl_any(se.find('End'),1.0)
        def base(f,a=a,b=b):
            v=a+(b-a)*smooth(f/max(life_f,1e-3)); return [v,v]
    elif sv.find('Easing/Start') is not None and (sv.find('Easing/Start/X') is not None or sv.find('Easing/Start/Y') is not None):
        s=vec_center(sv,'Easing/Start',default=1.0); e=vec_center(sv,'Easing/End',default=1.0)
        def base(f,s=s,e=e):
            u=smooth(f/max(life_f,1e-3)); return [s[0]+(e[0]-s[0])*u, s[1]+(e[1]-s[1])*u]
    elif pva is not None:
        s0=vec_center(sv,'PVA/Scale',default=1.0); v=vec_center(sv,'PVA/Velocity'); a=vec_center(sv,'PVA/Acceleration')
        def base(f,s0=s0,v=v,a=a): return [s0[i]+v[i]*f+0.5*a[i]*f*f for i in range(2)]
    elif sipva is not None:
        s0=fl_any(sv.find('SinglePVA/Scale/Center') if len(sv.find('SinglePVA/Scale')) else sv.find('SinglePVA/Scale'),1.0)
        v=fl_any(sv.find('SinglePVA/Velocity/Center') if len(sv.find('SinglePVA/Velocity')) else sv.find('SinglePVA/Velocity'),0.0)
        a=fl_any(sv.find('SinglePVA/Acceleration/Center') if len(sv.find('SinglePVA/Acceleration')) else sv.find('SinglePVA/Acceleration'),0.0)
        def base(f,s0=s0,v=v,a=a):
            x=s0+v*f+0.5*a*f*f; return [x,x]
    elif sv.find('Fixed/Scale') is not None:
        p=vec_fixed(sv,'Fixed/Scale',default=1.0)
        def base(f,p=p): return [p[0],p[1]]
    else:
        def base(f): return [1.0,1.0]
    if kx is None and ky is None: return base
    def fn(f,base=base,kx=kx,ky=ky):
        b=base(f); out=[b[0],b[1]]
        vx=eval_keys(kx,f) if kx else None
        vy=eval_keys(ky,f) if ky else None
        if vx is not None: out[0]=vx
        elif vy is not None and kx is None: out[0]=vy
        if vy is not None: out[1]=vy
        elif vx is not None and ky is None: out[1]=vx
        return out
    return fn

def make_rot_fn(n,life_f):
    rv=n.find('RotationValues')
    if rv is None: return lambda f:0.0
    rt=(rv.findtext('Type') or '0').strip()
    keys_el=rv.find('RotationFCurve/FCurve/Keys')
    kz=kx=None; k=None
    if keys_el is not None:
        kz=fcurve_axis(keys_el,'Z'); kx=fcurve_axis(keys_el,'X')
    if rv.find('PVA/Rotation') is not None:
        r0=vec_center(rv,'PVA/Rotation'); v=vec_center(rv,'PVA/Velocity'); a=vec_center(rv,'PVA/Acceleration')
        def base(f,r0=r0,v=v,a=a): return r0[2]+v[2]*f+0.5*a[2]*f*f
    elif rv.find('Easing/Start') is not None:
        s=vec_center(rv,'Easing/Start'); e=vec_center(rv,'Easing/End')
        def base(f,s=s,e=e): return s[2]+(e[2]-s[2])*smooth(f/max(life_f,1e-3))
    elif rv.find('AxisPVA') is not None:
        r0=fl_any(rv.find('AxisPVA/Rotation'),0.0) if rv.find('AxisPVA/Rotation') is not None else 0.0
        v=fl_any(rv.find('AxisPVA/Velocity'),0.0); a=fl_any(rv.find('AxisPVA/Acceleration'),0.0)
        # 兼容 <Rotation><Center> 结构
        if rv.find('AxisPVA/Rotation/Center') is not None: r0=fl(rv,'AxisPVA/Rotation/Center')
        if rv.find('AxisPVA/Velocity/Center') is not None: v=fl(rv,'AxisPVA/Velocity/Center')
        if rv.find('AxisPVA/Acceleration/Center') is not None: a=fl(rv,'AxisPVA/Acceleration/Center')
        def base(f,r0=r0,v=v,a=a): return r0+v*f+0.5*a*f*f
    elif rv.find('AxisEasing') is not None:
        a=fl(rv,'AxisEasing/Rotation/Start/Center'); b=fl(rv,'AxisEasing/Rotation/End/Center')
        def base(f,a=a,b=b): return a+(b-a)*smooth(f/max(life_f,1e-3))
    elif rv.find('Fixed/Rotation/Z') is not None:
        z=fl(rv,'Fixed/Rotation/Z')
        def base(f,z=z): return z
    else:
        def base(f): return 0.0
    keys=kz if kz else kx
    if not keys: return base
    def fn(f,base=base,keys=keys):
        v=eval_keys(keys,f)
        return base(f) if v is None else v
    return fn

def color_ch(el, ch, default=255.0):
    # Effekseer 的工程文件只写「不是 255」的通道，省略的通道就是满值 255；
    # 通道值有两种写法：<R>128</R> 或 <R><Center>127</Center><Min>…</Min></R>。
    if el is None: return default
    c=el.find(ch)
    if c is None: return default
    s=((c.findtext('Center') if len(c) else c.text) or '').strip()
    try: return float(s) if s!='' else default
    except ValueError: return default

def color_group(k, prefix):
    # 该版工程文件的枚举：0=固定，1=随机，2=缓动；空/3 视为固定
    mode=(k.findtext(prefix) or '').strip() or '0'
    if mode=='1':
        el=k.find(prefix+'_Random')
        c=[color_ch(el, ch) for ch in 'RGBA']
        return c,c
    if mode=='2':
        el=k.find(prefix+'_Easing')
        a=[color_ch(el.find('Start') if el is not None else None, c) for c in 'RGBA']
        b=[color_ch(el.find('End') if el is not None else None, c) for c in 'RGBA']
        return a,b
    el=k.find(prefix+'_Fixed')
    c=[color_ch(el, ch) for ch in 'RGBA']
    return c,c

def color_present(k, prefix):
    return any(k.find(prefix+s) is not None for s in ('_Fixed','_Random','_Easing'))

def extract_color(n, draw_type):
    cands=[]
    if draw_type=='4': cands=['Ring']
    elif draw_type=='3': cands=['Ribbon']
    cands += ['Sprite','Ribbon','Ring','Track','Model']
    for kind in cands:
        k=n.find(f'DrawingValues/{kind}')
        if k is None: continue
        try:
            if kind=='Ring':
                best=None; best_score=-1.0
                for prefix in ('CenterColor','InnerColor','OuterColor'):
                    if not color_present(k, prefix): continue
                    a,b=color_group(k, prefix)
                    score=max(a[3], b[3])
                    if score>best_score:
                        best_score=score; best=(a,b)
                if best is not None: return best
                continue
            if not color_present(k, 'ColorAll'): continue
            return color_group(k, 'ColorAll')
        except Exception:
            pass
    return [255,255,255,255],[255,255,255,255]

def extract_uv(n, texw, texh):
    uv=txt(n,'RendererCommonValues','UV')
    res={'uv':[0.0,0.0,1.0,1.0],'anim':None}
    if uv=='1':
        sx=fl(n,'RendererCommonValues/UVFixed/Size/X'); sy=fl(n,'RendererCommonValues/UVFixed/Size/Y')
        if sx<=0: sx=texw
        if sy<=0: sy=texh
        stx=fl(n,'RendererCommonValues/UVFixed/Start/X'); sty=fl(n,'RendererCommonValues/UVFixed/Start/Y')
        u0=max(0.0,min(1.0,stx/texw)); v0=max(0.0,min(1.0,sty/texh))
        u1=max(0.0,min(1.0,(stx+sx)/texw)); v1=max(0.0,min(1.0,(sty+sy)/texh))
        if u1-u0>0.01 and v1-v0>0.01: res['uv']=[u0,v0,u1,v1]
    elif uv=='3':
        nx=int(fl(n,'RendererCommonValues/UVAnimation/FrameCountX',default=1)); ny=int(fl(n,'RendererCommonValues/UVAnimation/FrameCountY',default=1))
        nx=max(1,min(16,nx)); ny=max(1,min(16,ny))
        if nx*ny>1:
            res['anim']={'cols':nx,'rows':ny,'fps':15.0}
    return res

def quantile(vals,q):
    s=sorted(vals)
    if not s: return 1.0
    i=(len(s)-1)*q; lo=int(math.floor(i)); hi=min(len(s)-1,lo+1); f=i-lo
    return s[lo]*(1-f)+s[hi]*f

# gather files by pack
files=[]
for packdir in sorted(os.listdir(ROOT)):
    if packdir in SKIP_PACKS or not os.path.isdir(os.path.join(ROOT,packdir)): continue
    for f in glob.glob(os.path.join(ROOT,packdir,'**','*.efkproj'),recursive=True): files.append((packdir,f))
print('projects',len(files))

tex_by_hash={}; tex_meta={}
def register_tex(full):
    b=open(full,'rb').read(); h=hashlib.md5(b).hexdigest()[:12]
    if h not in tex_by_hash:
        fn=f'ef_{h}.png'; p=os.path.join(TEXDIR,fn)
        if not os.path.exists(p): open(p,'wb').write(b)
        w,hh=png_dims(b); tex_by_hash[h]=fn; tex_meta[fn]={'w':w,'h':hh,'bytes':len(b)}
    return tex_by_hash[h]

class Node:
    __slots__=('el','name','depth','parent','children','dt','loc','scl','rot','life_f','off_s','tex','full')
    def __init__(self):
        self.children=[]

effects=[]; used_names=collections.Counter(); skipped_proj=[]; node_err=0
for pack,f in files:
    try: root=ET.parse(f).getroot().find('Root')
    except Exception as e: skipped_proj.append((f,'parse')); continue
    if root is None: skipped_proj.append((f,'noroot')); continue
    d=os.path.dirname(f)
    def mknode(el,parent,depth):
        nd=Node(); nd.el=el; nd.parent=parent; nd.depth=depth
        nd.name=(el.findtext('Name') or '').strip()
        nd.dt=txt(el,'DrawingValues','Type')
        lf=fl(el,'CommonValues/Life/Center',default=-1.0)
        if lf<=0: lf=fl(el,'CommonValues/Life/Max',default=-1.0)
        if lf<=0: lf=60.0
        nd.life_f=min(max(lf,1.0),2400.0)
        goc=fl(el,'CommonValues/GenerationTimeOffset/Center',default=-1.0)
        if goc<0:
            go=txt(el,'CommonValues','GenerationTimeOffset'); goc=float(go) if go else 0.0
        nd.off_s=max(0.0,min(2.0,goc/60.0))
        nd.tex=txt(el,'RendererCommonValues','ColorTexture')
        nd.full=None
        tl=nd.tex.lower()
        if tl.endswith('.png') and el.find('CommonValues') is not None:
            mp=os.path.join(d,nd.tex.replace('/', os.sep).replace('\\', os.sep))
            if os.path.exists(mp):
                model_path=txt(el,'DrawingValues','Model','Model')
                if not (nd.dt in ('5','6') and (model_path=='' or model_path.lower().endswith(('.fbx','.efkmodel')))):
                    nd.full=mp
        try:
            nd.loc=make_loc_fn(el,nd.life_f); nd.scl=make_scl_fn(el,nd.life_f); nd.rot=make_rot_fn(el,nd.life_f)
        except Exception as e:
            nd.loc=lambda f:[0.0,0.0,0.0]; nd.scl=lambda f:[1.0,1.0]; nd.rot=lambda f:0.0
        for k in el.findall('Children/Node'):
            nd.children.append(mknode(k,nd,depth+1))
        return nd
    rootnode=mknode(root,None,0)
    leaves=[]
    def collect(nd):
        if nd.full is not None: leaves.append(nd)
        for c in nd.children: collect(c)
    for c in rootnode.children: collect(c)
    if not leaves: skipped_proj.append((f,'no drawable png node')); continue

    recs=[]
    for nd in leaves:
        el=nd.el
        try:
            fn=register_tex(nd.full); tm=tex_meta[fn]
            life=min(max(nd.life_f/60.0,0.04),3.0)
            gt=txt(el,'CommonValues','GenerationTime'); gtc=fl(el,'CommonValues/GenerationTime/Center',default=-1.0)
            gen_f=gtc if gtc>=0 else (float(gt) if gt else 1.0)
            gen_s=max(0.0167,min(0.5,gen_f/60.0))
            inf=txt(el,'CommonValues/MaxGeneration/Infinite').lower()=='true'
            mg=fl(el,'CommonValues/MaxGeneration/Value',default=0.0)
            if inf: count=10
            elif mg>0: count=int(min(32,mg))
            else: count=1
            off_s=max(0.0,min(2.0,nd.off_s))
            c0,c1=extract_color(el,nd.dt)
            fade_in=fl(el,'RendererCommonValues/FadeIn/Frame')/60.0 if txt(el,'RendererCommonValues/FadeInType')=='1' else 0.0
            fade_out=fl(el,'RendererCommonValues/FadeOut/Frame')/60.0 if txt(el,'RendererCommonValues/FadeOutType')=='1' else 0.0
            fade_in=min(max(fade_in,0.0),life*0.8); fade_out=min(max(fade_out,0.0),life*0.8)
            uvinfo=extract_uv(el,tm['w'],tm['h'])
            nm=nd.name
            if not nm or nm.lower() in ('node','root') or nm.isdigit():
                nm=os.path.splitext(os.path.basename(nd.full))[0]
            # 环带：Outer / Inner 半径比（Outer=1 为基准），半径乘 Outer
            ring_inner=None; ring_segs=36; outer_mult=1.0
            if nd.dt=='4':
                rk=el.find('DrawingValues/Ring')
                if rk is not None:
                    ox=fl(rk,'Outer_Fixed/Location/X',default=1.0)
                    ix=fl(rk,'Inner_Fixed/Location/X',default=0.0)
                    if ox>1e-4:
                        ring_inner=max(0.0,min(0.97,ix/ox)); outer_mult=max(0.05,min(4.0,ox))
                    vc=int(fl(rk,'VertexCount',default=36))
                    ring_segs=max(12,min(72,vc))
            # 选择打分用的本层端点（不含父层）
            p0=nd.loc(0.0); p1=nd.loc(life*60.0)
            s0=nd.scl(0.0); s1=nd.scl(life*60.0)
            s0=[s0[0]*outer_mult,s0[1]*outer_mult]; s1=[s1[0]*outer_mult,s1[1]*outer_mult]
            name=nm; k=2
            while name in [r['name'] for r in recs]:
                name=f'{nm} {k}'; k+=1
            is_ring=(nd.dt=='4')
            lname_l=name.lower()
            # 环带朝向：法阵 / 地面圈 / 漩涡类贴地画；激光 / 火焰柱等横截面环朝镜头（屏幕圆）
            ground_ring = any(x in lname_l for x in ['circle','ring','whirl','magic','ground','floor','地面','法阵','リング','bg'])
            ring_mode = 0 if ground_ring else 1
            if is_ring: track=2 if ring_mode==0 else 0
            elif any(x in lname_l for x in ['circle','ring','shockwave','ground','floor','法阵']): track=2
            elif any(x in lname_l for x in ['glow','flash','light','flare','laser','beam','lightning','line']): track=0
            else: track=1
            recs.append({'node':nd,'name':name,'life':life,'off':off_s,'interval':gen_s,'count':count,'tex':fn,'uv':uvinfo,'c0':c0,'c1':c1,
                         'fade_in':fade_in,'fade_out':fade_out,'ring_inner':ring_inner,'ring_segs':ring_segs,'ring_mode':int(ring_mode),'outer':outer_mult,'track':track,
                         'p0':p0,'p1':p1,'s0':s0,'s1':s1,'rot_fn':nd.rot,'dt':nd.dt})
        except Exception as e:
            node_err+=1; print('NODE ERR',os.path.basename(f),e); continue
    if not recs: skipped_proj.append((f,'no drawable png node')); continue
    # cap 12 layers pick by importance, keep original order
    if len(recs)>12:
        idxs=sorted(range(len(recs)), key=lambda i: -(recs[i]['count']*max(recs[i]['s0']+recs[i]['s1'])*(1.0/recs[i]['life'])))
        keep=set(idxs[:12]); recs=[r for i,r in enumerate(recs) if i in keep]
    t_end_max=max(r['off']+(r['count']-1)*r['interval']+r['life'] for r in recs)
    dur=min(3.5,max(0.45,t_end_max))
    if t_end_max>3.5:
        ts=3.5/t_end_max
        for r in recs:
            r['life']=max(0.05,round(r['life']*ts,3)); r['off']=round(r['off']*ts,3); r['interval']=round(max(0.012,r['interval']*ts),4)
            r['fade_in']=round(min(r['fade_in']*ts,r['life']*0.8),3); r['fade_out']=round(min(r['fade_out']*ts,r['life']*0.8),3)
    # ── 采样：位置/缩放/旋转带父链随动；颜色带缓动 ─────────────────
    for r in recs:
        nd=r['node']; life=r['life']; off=r['off']; life_f=life*60.0
        wpos=[]; wscl=[]; wrot=[]; cols=[]
        for k in range(K):
            u=k/(K-1); age_f=u*life_f; t_abs=off+u*life
            p=nd.loc(age_f); sc=nd.scl(age_f); rr=nd.rot(age_f)
            sc=[sc[0]*r['outer'],sc[1]*r['outer']]
            a=nd.parent; guard=0
            while a is not None and guard<16:
                guard+=1
                ff=max(0.0,min(a.life_f,(t_abs-a.off_s)*60.0))
                ap=a.loc(ff); p=[p[i]+ap[i] for i in range(3)]
                asc=a.scl(ff); sc=[sc[0]*asc[0],sc[1]*asc[1]]
                rr+=a.rot(ff)
                a=a.parent
            wpos.append(p); wscl.append(sc); wrot.append(rr)
            uu=smooth(u); cols.append([r['c0'][i]+(r['c1'][i]-r['c0'][i])*uu for i in range(4)])
        r['wpos']=wpos; r['wscl']=wscl; r['wrot']=wrot; r['cols_s']=cols
    # 父层：最近的「被保留的」可绘制祖先
    idx_of={id(r['node']):i for i,r in enumerate(recs)}
    def nearest_kept_parent(nd):
        a=nd.parent
        while a is not None:
            if id(a) in idx_of: return idx_of[id(a)]
            a=a.parent
        return None
    for i,r in enumerate(recs):
        pidx=nearest_kept_parent(r['node'])
        r['parent']=pidx
        if pidx is None:
            r['pos']=r['wpos']
        else:
            par=recs[pidx]; rel=[]
            for k in range(K):
                u=k/(K-1); t_abs=r['off']+u*r['life']
                up=max(0.0,min(1.0,(t_abs-par['off'])/max(par['life'],1e-4)))
                fx=up*(K-1); i0=int(math.floor(fx)); i1=min(K-1,i0+1); ff=min(1.0,max(0.0,fx-i0))
                pp=[par['wpos'][i0][j]+(par['wpos'][i1][j]-par['wpos'][i0][j])*ff for j in range(3)]
                rel.append([r['wpos'][k][j]-pp[j] for j in range(3)])
            r['pos']=rel
    # ── 稳健归一化：中位数半径 + 超大层截断 ─────────────────────────
    exts=[]
    for r in recs:
        e=0.0
        for k in range(K):
            p=r['pos'][k]; s=r['wscl'][k]
            d=math.sqrt(p[0]*p[0]+p[1]*p[1]+p[2]*p[2])+0.5*max(abs(s[0]),abs(s[1]))
            e=max(e,d)
        r['ext']=max(e,0.02)
        exts.append(r['ext'])
    R=max(quantile(exts,0.5),0.08)
    kk=min(1.15/R,50.0)
    layers=[]
    for r in recs:
        tf=min(1.0, TRUNC_RATIO*R/r['ext'])
        kkt=kk*tf
        pos=[[round(c*kkt,3) for c in p] for p in r['pos']]
        scl=[[round(max(0.0005,w*kkt),3),round(max(0.0005,h*kkt),3)] for w,h in r['wscl']]
        rot=[round(x,1) for x in r['wrot']]
        col=[[int(max(0,min(255,round(x)))) for x in c] for c in r['cols_s']]
        layer={
            'name':r['name'],'track':r['track'],'tex':r['tex'],'uv':[round(x,4) for x in r['uv']['uv']],
            'p0':pos[0],'p1':pos[-1],'s0':scl[0],'s1':scl[-1],
            'rot0':rot[0],'rot1':rot[-1],'c0':col[0],'c1':col[-1],
            'count':r['count'],'life':round(r['life'],3),'offset':round(r['off'],3),'interval':round(r['interval'],4),
            'fade_in':round(r['fade_in'],3),'fade_out':round(r['fade_out'],3),
            'add':txt(r['node'].el,'RendererCommonValues/AlphaBlend')=='2',
            'pos':pos,'scl':scl,'rot':rot,'col':col,
        }
        if r['uv']['anim']: layer['anim']=r['uv']['anim']
        if r['parent'] is not None: layer['parent']=r['parent']
        if r['ring_inner'] is not None:
            layer['ring']={'inner':round(r['ring_inner'],3),'segs':r['ring_segs'],'mode':r['ring_mode']}
        layers.append(layer)
    accent=[210,218,240]; best=-1
    for l in layers:
        c=l['c0']; sat=(max(c[:3])-min(c[:3]))/255.0; sc=max(c[:3])/255.0*0.6+sat*0.8
        if sc>best and max(c[:3])>30: best=sc; accent=c[:3]
    stem=os.path.splitext(os.path.basename(f))[0]
    used_names[stem.lower()]+=1
    key=f'effekseer:{pack}/{stem}'
    dur_out=round(max(l['offset']+(l['count']-1)*l['interval']+l['life'] for l in layers),2)
    effects.append({'key':key,'name':stem,'pack':pack,'packtitle':'Engine','dur':dur_out,
                    'accent':accent,'layers':layers,'raw_radius':round(R,3)})

name_counts=collections.Counter(e['name'].lower() for e in effects)
for e in effects:
    if name_counts[e['name'].lower()]>1: e['name']=f"{e['name']} · {e['pack']}"
out={'effects':effects}
json.dump(out,open(os.path.join(OUT,'effekseer.json'),'w',encoding='utf-8'),ensure_ascii=False)
print('effects',len(effects),'tex',len(tex_meta),'tex MB',round(sum(v['bytes'] for v in tex_meta.values())/1e6,2),'json MB',round(os.path.getsize(os.path.join(OUT,'effekseer.json'))/1e6,2))
print('layers total',sum(len(e['layers']) for e in effects),'avg',round(sum(len(e['layers']) for e in effects)/max(1,len(effects)),2))
print('layer errs',node_err,'skipped',len(skipped_proj), skipped_proj[:10])
print('name duplicates resolved',sum(1 for e in effects if ' · ' in e['name']))
print('rings',sum(1 for e in effects for l in e['layers'] if 'ring' in l),'parents',sum(1 for e in effects for l in e['layers'] if 'parent' in l))
print('mean R',round(sum(e['raw_radius'] for e in effects)/max(1,len(effects)),2),'min',min(e['raw_radius'] for e in effects),'max',max(e['raw_radius'] for e in effects))
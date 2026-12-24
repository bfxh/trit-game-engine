# -*- coding: utf-8 -*-
"""引擎特效的层 / 组件名（836 个不重复原名）→ 中文名 + 英文名。

规则：
- 先剥掉末尾单独的数字（「残像 10」这种同名第二份），中文追加「·十」、英文追加「10」；
- 词元表逐词翻译（英文按驼峰 / 下划线拆词，日文按最长词条切分），词与词直接拼起来；
- 词表覆盖不到的名字进 EXACT 整名表；两者都没有 → 抛错（保证不把英文 / 假名漏进中文名）。
"""
import re
import unicodedata

_CN_DIGITS = "零一二三四五六七八九"


def cn_num(n: int) -> str:
    if n < 10:
        return _CN_DIGITS[n]
    if n < 20:
        return "十" + ("" if n == 10 else _CN_DIGITS[n - 10])
    if n < 100:
        return _CN_DIGITS[n // 10] + "十" + ("" if n % 10 == 0 else _CN_DIGITS[n % 10])
    if n < 1000:
        rest = n % 100
        tail = "" if rest == 0 else (("零" + _CN_DIGITS[rest]) if rest < 10 else cn_num(rest))
        return _CN_DIGITS[n // 100] + "百" + tail
    if n < 10000:
        rest = n % 1000
        tail = "" if rest == 0 else ("零" + cn_num(rest) if rest < 100 else cn_num(rest))
        return _CN_DIGITS[n // 1000] + "千" + tail
    return "".join(_CN_DIGITS[int(c)] for c in str(n))


# 英文词元（小写）→ (中文, 英文标题)
ASCII_TERMS = {
    "action": ("行动", "Action"),
    "attacted": ("吸附", "Attracted"),
    "attracted": ("吸附", "Attracted"),
    "aura": ("光环", "Aura"),
    "aurora": ("极光", "Aurora"),
    "b": ("B", "B"),
    "back": ("后层", "Back"),
    "base": ("基底", "Base"),
    "beams": ("光束", "Beams"),
    "bg": ("背景", "Background"),
    "big": ("大", "Big"),
    "bigger": ("更大", "Bigger"),
    "bloom": ("泛光", "Bloom"),
    "blur": ("模糊", "Blur"),
    "bright": ("明亮", "Bright"),
    "burst": ("爆发", "Burst"),
    "calve": ("弧光", "Calve"),
    "center": ("中心", "Center"),
    "circle": ("圆环", "Circle"),
    "color": ("着色", "Color"),
    "coloe": ("着色", "Color"),
    "core": ("核心", "Core"),
    "corecolor": ("核心着色", "Core Color"),
    "lineglow": ("线条辉光", "Line Glow"),
    "ringhead": ("光环头部", "Ring Head"),
    "cylinder": ("圆柱", "Cylinder"),
    "dark": ("暗影", "Dark"),
    "debris": ("碎片", "Debris"),
    "distortion": ("扭曲", "Distortion"),
    "drill": ("钻击", "Drill"),
    "egg": ("光蛋", "Egg"),
    "ember": ("余烬", "Ember"),
    "end": ("收尾", "End"),
    "energy": ("能量", "Energy"),
    "even": ("超", "Even"),
    "expander": ("扩张", "Expander"),
    "fall": ("瀑布", "Fall"),
    "faster": ("加速", "Faster"),
    "feather": ("羽毛", "Feather"),
    "fine": ("细", "Fine"),
    "fire": ("火焰", "Fire"),
    "fireline": ("火线", "Fireline"),
    "flame": ("烈焰", "Flame"),
    "flares": ("耀斑", "Flares"),
    "flash": ("闪光", "Flash"),
    "flashes": ("闪光", "Flashes"),
    "flare": ("耀斑", "Flare"),
    "fog": ("雾", "Fog"),
    "form": ("形态", "Form"),
    "front": ("前层", "Front"),
    "giza": ("锯齿", "Zigzag"),
    "gliow": ("辉光", "Glow"),
    "gloe": ("辉光", "Glow"),
    "glow": ("辉光", "Glow"),
    "grow": ("生长", "Grow"),
    "half": ("半", "Half"),
    "halo": ("光晕", "Halo"),
    "hammer": ("锤", "Hammer"),
    "head": ("头部", "Head"),
    "heavy": ("重型", "Heavy"),
    "hit": ("命中", "Hit"),
    "hitomi": ("瞳", "Hitomi"),
    "icicle": ("冰锥", "Icicle"),
    "impact": ("冲击", "Impact"),
    "ine": ("光痕", "Ine"),
    "inner": ("内圈", "Inner"),
    "ken": ("剑", "Ken"),
    "laser": ("激光", "Laser"),
    "light": ("光", "Light"),
    "lightwave": ("光波", "Lightwave"),
    "line": ("线", "Line"),
    "lines": ("线条", "Lines"),
    "main": ("主体", "Main"),
    "maru": ("圆", "Maru"),
    "mein": ("主体", "Main"),
    "mid": ("中", "Mid"),
    "mini": ("迷你", "Mini"),
    "moon": ("月", "Moon"),
    "motion": ("动感", "Motion"),
    "move": ("移动", "Move"),
    "moya": ("雾霭", "Moya"),
    "needle": ("针", "Needle"),
    "null": ("空", "Null"),
    "outer": ("外圈", "Outer"),
    "particle": ("粒子", "Particle"),
    "patricle": ("粒子", "Particle"),
    "photon": ("光子", "Photon"),
    "plate": ("光板", "Plate"),
    "poison": ("毒", "Poison"),
    "polygon": ("多边形", "Polygon"),
    "radiation": ("辐射", "Radiation"),
    "random": ("随机", "Random"),
    "ray": ("射线", "Ray"),
    "render": ("渲染", "Render"),
    "rgb": ("彩色", "RGB"),
    "ribbon": ("光带", "Ribbon"),
    "ring": ("光环", "Ring"),
    "ringgiza": ("锯齿光环", "Zigzag Ring"),
    "rot": ("旋转", "Rot"),
    "rotation": ("旋转", "Rotation"),
    "shield": ("护盾", "Shield"),
    "shock": ("冲击", "Shock"),
    "shockwave": ("冲击波", "Shockwave"),
    "shot": ("射击", "Shot"),
    "sigh": ("标记", "Sign"),
    "small": ("小", "Small"),
    "smoke": ("烟", "Smoke"),
    "soft": ("柔和", "Soft"),
    "spark": ("火花", "Spark"),
    "sparks": ("火花", "Sparks"),
    "sparkles": ("星光", "Sparkles"),
    "spit": ("喷吐", "Spit"),
    "splash": ("水花", "Splash"),
    "sprite": ("精灵", "Sprite"),
    "star": ("星", "Star"),
    "stars": ("群星", "Stars"),
    "stop": ("停止", "Stop"),
    "support": ("辅助", "Support"),
    "sword": ("剑", "Sword"),
    "swordkara": ("剑空", "Sword Kara"),
    "symbol": ("符号", "Symbol"),
    "temp": ("临时", "Temp"),
    "thunder": ("雷", "Thunder"),
    "top": ("顶部", "Top"),
    "track": ("轨迹", "Track"),
    "tracker": ("追踪器", "Tracker"),
    "trail": ("拖尾", "Trail"),
    "tubu": ("粒", "Particle"),
    "twinkle": ("闪烁", "Twinkle"),
    "uv": ("纹理", "UV"),
    "variation": ("变体", "Variation"),
    "water": ("水", "Water"),
    "wave": ("波", "Wave"),
    "whirl": ("旋涡", "Whirl"),
    "wind": ("风", "Wind"),
    "ya": ("箭", "Ya"),
    "yuki": ("雪", "Yuki"),
    "zero": ("零", "Zero"),
}

# 日文 / 汉字词条 → (中文, 英文)；按最长匹配切分
CJK_TERMS = {
    "レンズフレア": ("镜头光晕", "Lens Flare"),
    "リボンから出るキラキラ": ("光带散出闪亮", "Ribbon Sparkles"),
    "中心からの光余韻": ("中心之光余韵", "Center Light Afterglow"),
    "中心からの光": ("中心之光", "Center Light"),
    "先端からの飛び散り": ("尖端飞溅", "Tip Scatter"),
    "地上リングギザ外": ("地面锯齿光环外圈", "Ground Zigzag Ring Outer"),
    "地上リングギザ": ("地面锯齿光环", "Ground Zigzag Ring"),
    "リング外枠インパクト": ("光环外框冲击", "Ring Outer Frame Impact"),
    "リング白ブチ": ("白边光环", "White-Edged Ring"),
    "リング外枠": ("光环外框", "Ring Outer Frame"),
    "着弾時衝撃リング柱": ("着弹时冲击光环柱", "Impact Ring Pillar"),
    "衝撃リングギザギザ": ("锯齿冲击光环", "Zigzag Impact Ring"),
    "衝撃リング外枠": ("冲击光环外框", "Impact Ring Outer Frame"),
    "衝撃リング白": ("白色冲击光环", "White Impact Ring"),
    "衝撃リング": ("冲击光环", "Impact Ring"),
    "着弾時衝撃リング": ("着弹时冲击光环", "Impact Ring"),
    "着弾リング": ("着弹光环", "Impact Ring"),
    "着弾時煙": ("着弹时烟", "Impact Smoke"),
    "衝撃波": ("冲击波", "Shockwave"),
    "衝撃生業用": ("冲击特效", "Impact Fx"),
    "残像": ("残影", "Afterimage"),
    "斬撃後の爆風": ("斩击后爆风", "Slash Blast"),
    "斬撃後の爆風": ("斩击后爆风", "Slash Blast"),
    "ギザ": ("锯齿", "Zigzag"),
    "枠": ("框", "Frame"),
    "外枠": ("外框", "Outer Frame"),
    "内側": ("内圈", "Inner"),
    "側": ("侧", "Side"),
    "インパクト": ("冲击", "Impact"),
    "ブチ": ("镶边", "Border"),
    "着色": ("着色", "Color"),
    "段目": ("段", "Stage"),
    "〆": ("终结", "Final"),
    "もや": ("雾霭", "Haze"),
    "の": ("", ""),
    "から": ("", ""),
    "出る": ("", ""),
    "用": ("用", "For"),
    "パーティクル": ("粒子", "Particle"),
    "ビルボード": ("公告板", "Billboard"),
    "ハイライト": ("高光", "Highlight"),
    "ヘックス": ("六边形", "Hex"),
    "スクロール": ("滚动", "Scroll"),
    "ギザギザリング": ("锯齿光环", "Zigzag Ring"),
    "ギザギザ": ("锯齿", "Zigzag"),
    "ギザリング": ("锯边光环", "Giza Ring"),
    "クロス": ("交叉", "Cross"),
    "グロー画像": ("辉光图像", "Glow Image"),
    "グロー": ("辉光", "Glow"),
    "ナイフ軌跡": ("飞刀轨迹", "Knife Trail"),
    "ナイフ": ("飞刀", "Knife"),
    "リボン本体": ("光带本体", "Ribbon Body"),
    "リボン": ("光带", "Ribbon"),
    "キラキラ": ("闪亮", "Twinkle"),
    "つぶつぶ": ("颗粒", "Specks"),
    "もわ": ("雾霭", "Haze"),
    "ほし": ("星", "Star"),
    "フレア": ("耀斑", "Flare"),
    "ライン": ("线条", "Line"),
    "リング": ("光环", "Ring"),
    "カラー": ("着色", "Color"),
    "模様": ("花纹", "Pattern"),
    "魔法陣": ("法阵", "Magic Circle"),
    "魔方陣": ("法阵", "Magic Circle"),
    "六芒星": ("六芒星", "Hexagram"),
    "平面弾丸": ("平面弹丸", "Flat Bullet"),
    "外に伸びる筋": ("外伸光筋", "Outer Tendril"),
    "衝撃生業用": ("冲击特效", "Impact Fx"),
    "一段目": ("第一段", "Stage 1"),
    "二段目": ("第二段", "Stage 2"),
    "後半": ("后半", "Rear Half"),
    "最初": ("最初", "First"),
    "最後": ("最后", "Last"),
    "最終": ("最终", "Final"),
    "着弾時": ("着弹时", "On Hit"),
    "着弾": ("着弹", "Impact"),
    "消滅時": ("消散时", "On Vanish"),
    "消滅": ("消散", "Vanish"),
    "振り下ろし": ("劈下", "Overhead Swing"),
    "振り": ("挥", "Swing"),
    "気の上昇": ("气流上升", "Rising Aura"),
    "周囲": ("周围", "Surround"),
    "回る": ("旋转", "Rotating"),
    "押さえつけ": ("压制", "Press"),
    "先端": ("尖端", "Tip"),
    "飛び散り": ("飞溅", "Scatter"),
    "子ノード": ("子节点", "Child Node"),
    "ノード": ("节点", "Node"),
    "輪っか": ("圆环", "Loop"),
    "余韻": ("余韵", "Afterglow"),
    "拡散": ("扩散", "Spread"),
    "拡大": ("放大", "Expand"),
    "収縮": ("收缩", "Shrink"),
    "上昇": ("上升", "Rising"),
    "追走": ("追随", "Chase"),
    "追跡": ("追踪", "Track"),
    "追尾": ("追踪", "Homing"),
    "広がり": ("扩散", "Spread"),
    "広がる": ("扩散", "Spreading"),
    "蹴りの軌跡": ("踢击轨迹", "Kick Trail"),
    "蹴りブラー": ("踢击模糊", "Kick Blur"),
    "蹴り": ("踢击", "Kick"),
    "カラフル": ("多彩", "Colorful"),
    "ブラー": ("模糊", "Blur"),
    "軌跡": ("轨迹", "Trail"),
    "剣からの炎": ("剑出烈焰", "Sword Flame"),
    "剣振り": ("挥剑", "Sword Swing"),
    "剣跡": ("剑迹", "Sword Trail"),
    "剣線": ("剑线", "Sword Line"),
    "剣": ("剑", "Sword"),
    "孤斬撃": ("孤斩击", "Lone Slash"),
    "斬撃": ("斩击", "Slash"),
    "衝撃": ("冲击", "Impact"),
    "爆発": ("爆炸", "Explosion"),
    "発": ("发", "Burst"),
    "撃": ("击", "Impact"),
    "斬": ("斩", "Slash"),
    "打撃": ("打击", "Strike"),
    "破裂": ("破裂", "Rupture"),
    "爆風": ("爆风", "Blast"),
    "炎高速": ("高速烈焰", "Fast Flame"),
    "炎上がる": ("升腾烈焰", "Rising Flame"),
    "炎": ("烈焰", "Flame"),
    "火の粉": ("火星", "Sparks"),
    "火の尻尾": ("火焰尾焰", "Fire Tail"),
    "火の玉": ("火球", "Fireball"),
    "火尻尾": ("火尾焰", "Fire Tail"),
    "火": ("火焰", "Fire"),
    "尻尾": ("尾焰", "Tail"),
    "熱線": ("热线", "Heat Ray"),
    "冷気": ("寒气", "Chill"),
    "溶岩": ("熔岩", "Lava"),
    "本体": ("本体", "Body"),
    "色付け": ("着色", "Tint"),
    "立体": ("立体", "Solid"),
    "球体": ("球体", "Sphere"),
    "砂煙": ("沙烟", "Sand Smoke"),
    "煙": ("烟", "Smoke"),
    "星反転": ("星反转", "Star Flip"),
    "星型": ("星形", "Star Shape"),
    "星": ("星", "Star"),
    "月": ("月", "Moon"),
    "時計": ("时钟", "Clock"),
    "矢黄色": ("黄色箭", "Yellow Arrow"),
    "矢緑": ("绿色箭", "Green Arrow"),
    "矢": ("箭", "Arrow"),
    "岩": ("岩", "Rock"),
    "花びら": ("花瓣", "Petal"),
    "回復": ("回复", "Heal"),
    "湯気": ("蒸汽", "Steam"),
    "単体": ("单体", "Single"),
    "地面": ("地面", "Ground"),
    "地上": ("地面", "Ground"),
    "背景": ("背景", "Background"),
    "中心": ("中心", "Center"),
    "柱の足元": ("光柱脚下", "Pillar Base"),
    "柱中心": ("光柱中心", "Pillar Center"),
    "柱": ("光柱", "Pillar"),
    "足元": ("脚下", "Foot"),
    "登る": ("上升", "Rising"),
    "風": ("风", "Wind"),
    "登": ("上升", "Rise"),
    "光": ("光", "Light"),
    "上": ("上", "Top"),
    "下": ("下", "Bottom"),
    "右": ("右", "Right"),
    "左": ("左", "Left"),
    "右上": ("右上", "Top Right"),
    "右下": ("右下", "Bottom Right"),
    "左上": ("左上", "Top Left"),
    "左下": ("左下", "Bottom Left"),
    "横軸": ("横轴", "Horizontal Axis"),
    "縦軸": ("纵轴", "Vertical Axis"),
    "大丸": ("大圆", "Big Round"),
    "大きい": ("大", "Big"),
    "大": ("大", "Big"),
    "小": ("小", "Small"),
    "粒子": ("粒子", "Particle"),
    "粒": ("粒子", "Particle"),
    "つぶ": ("颗粒", "Specks"),
    "←": ("左向", "Left"),
    "→": ("右向", "Right"),
    "細かい": ("细碎", "Fine"),
    "線": ("线", "Line"),
    "跡": ("迹", "Trail"),
    "波": ("波", "Wave"),
    "雷": ("雷", "Thunder"),
    "刃": ("刃", "Edge"),
    "基本": ("基础", "Basic"),
    "部分": ("部分", "Part"),
    "斜め": ("斜", "Slant"),
    "後": ("后", "Rear"),
    "前": ("前", "Front"),
    "中": ("中", "Mid"),
    "全": ("全", "Full"),
    "半": ("半", "Half"),
    "外": ("外", "Outer"),
    "内": ("内", "Inner"),
    "赤": ("红", "Red"),
    "白": ("白", "White"),
    "黄": ("黄", "Yellow"),
    "緑": ("绿", "Green"),
    "青": ("青", "Cyan"),
    "色": ("色", "Color"),
    "針": ("针", "Needle"),
    "移動": ("移动", "Move"),
    "呼吸": ("呼吸", "Breath"),
    "メイン": ("主体", "Main"),
    "始め": ("起始", "Start"),
    "終": ("结束", "End"),
    "上昇ライン": ("上升线", "Rising Line"),
    "回転": ("旋转", "Rotation"),
    "発生": ("产生", "Spawn"),
    "本体1": ("本体一", "Body 1"),
}

# 整名覆盖（键 = 全角转半角并去掉末尾「 数字」后的原样名字，大小写敏感）
EXACT = {
    "*衝撃生業用": ("冲击特效", "Impact Fx"),
    "t0007": ("轨迹七", "Trail 7"),
    "Egg Zero": ("零点光蛋", "Egg Zero"),
    "Calve": ("弧光", "Calve"),
    "Sigh": ("标记", "Sign"),
    "Ine6": ("光痕六", "Ine 6"),
    "ya1": ("箭一", "Ya 1"),
    "ya2": ("箭二", "Ya 2"),
    "maru": ("圆", "Maru"),
    "maru2": ("圆二", "Maru 2"),
    "ish": ("石", "Stone"),
    "isi": ("石", "Stone"),
    "isi2": ("石二", "Stone 2"),
    "ken": ("剑", "Ken"),
    "yuki": ("雪", "Yuki"),
    "yuki2": ("雪二", "Yuki 2"),
    "hitomi": ("瞳", "Hitomi"),
    "moya": ("雾霭", "Haze"),
    "Aurora_B": ("极光乙", "Aurora B"),
    "Ring_ｈｅａｄ": ("光环头部", "Ring Head"),
    "UVスクロール1": ("纹理滚动一", "UV Scroll 1"),
    "UVスクロール2": ("纹理滚动二", "UV Scroll 2"),
    "〆爆風斜め": ("终结爆风斜", "Final Slant Blast"),
    "〆爆風斜め2": ("终结爆风斜二", "Final Slant Blast 2"),
    "〆針": ("终结针", "Final Needle"),
    "〆つぶつぶ": ("终结颗粒", "Final Specks"),
    "〆リング": ("终结光环", "Final Ring"),
    "Gloｗ": ("辉光", "Glow"),
    "Gloｗ 2": ("辉光", "Glow"),
    "gliow大": ("大辉光", "Big Glow"),
    "glow大": ("大辉光", "Big Glow"),
    "Fire_Variation1": ("火焰变体一", "Fire Variation 1"),
    "Fire_Variation2": ("火焰变体二", "Fire Variation 2"),
    "Fire_Variation3": ("火焰变体三", "Fire Variation 3"),
    "FireCoreNull": ("火焰核心空", "Fire Core Null"),
    "FlameRadiation": ("烈焰辐射", "Flame Radiation"),
    "FlareMini": ("迷你耀斑", "Mini Flare"),
    "Flash_End": ("闪光收尾", "Flash End"),
    "Glow_Distortion": ("辉光扭曲", "Glow Distortion"),
    "GlowRGB": ("彩色辉光", "RGB Glow"),
    "CoreMain": ("核心主体", "Core Main"),
    "CoreMein": ("核心主体", "Core Main"),
    "CoreColor": ("核心着色", "Core Color"),
    "CoreGlow": ("核心辉光", "Core Glow"),
    "BaseLight": ("基底光", "Base Light"),
    "EvenBiggerLaser": ("超大激光", "Even Bigger Laser"),
    "Even Bigger Laser": ("超大激光", "Even Bigger Laser"),
    "FineColor4": ("细色四", "Fine Color 4"),
    "FineMain4": ("细主体四", "Fine Main 4"),
    "FineMain8": ("细主体八", "Fine Main 8"),
    "LineColoe": ("线条着色", "Line Color"),
    "LineColor": ("线条着色", "Line Color"),
    "LineMein": ("线条主体", "Line Main"),
    "LineMain": ("线条主体", "Line Main"),
    "LineGlow": ("线条辉光", "Line Glow"),
    "MidLineRender": ("中线渲染", "Mid Line Render"),
    "Mid Line Render": ("中线渲染", "Mid Line Render"),
    "HeavyLineRender": ("重型线渲染", "Heavy Line Render"),
    "Heavy Line Render": ("重型线渲染", "Heavy Line Render"),
    "LightLineRender": ("光束线渲染", "Light Line Render"),
    "Light Line Render": ("光束线渲染", "Light Line Render"),
    "Light Beams": ("光束", "Light Beams"),
    "LightLines": ("光束线条", "Light Lines"),
    "SupportThunder": ("辅助雷", "Support Thunder"),
    "SwordGlow": ("剑辉光", "Sword Glow"),
    "SwordLineGlow": ("剑线辉光", "Sword Line Glow"),
    "SwordLine": ("剑线", "Sword Line"),
    "SwordMein": ("剑主体", "Sword Main"),
    "SwordKara": ("剑空", "Sword Kara"),
    "Swordkara": ("剑空", "Sword Kara"),
    "TubuGloe": ("粒子辉光", "Particle Glow"),
    "tubuGlow": ("粒子辉光", "Particle Glow"),
    "patricle1": ("粒子一", "Particle 1"),
    "Patricle1": ("粒子一", "Particle 1"),
    "Particle01": ("粒子一", "Particle 1"),
    "Particle02": ("粒子二", "Particle 2"),
    "particle01": ("粒子一", "Particle 1"),
    "particle02": ("粒子二", "Particle 2"),
    "Particle_Soft": ("柔和粒子", "Soft Particle"),
    "particle_Distortion": ("粒子扭曲", "Particle Distortion"),
    "particle_LineColor": ("粒子线条着色", "Particle Line Color"),
    "particle_Main": ("粒子主体", "Particle Main"),
    "particleColor": ("粒子着色", "Particle Color"),
    "particleGlow": ("粒子辉光", "Particle Glow"),
    "particleMain": ("粒子主体", "Particle Main"),
    "Shock_wave_ring004": ("冲击波光环四", "Shock Wave Ring 4"),
    "Shock_wave001": ("冲击波一", "Shock Wave 1"),
    "Shockwave_End": ("冲击波收尾", "Shockwave End"),
    "RIngNull": ("空光环", "Ring Null"),
    "Circle Render": ("圆环渲染", "Circle Render"),
    "Inner Symbol": ("内部符号", "Inner Symbol"),
    "Outer Ring": ("外圈光环", "Outer Ring"),
    "HalfRing": ("半环", "Half Ring"),
    "Wind_RingPolygon": ("风环多边形", "Wind Ring Polygon"),
    "Wind_Sprite": ("风精灵贴图", "Wind Sprite"),
    "Wind_Ring": ("风环", "Wind Ring"),
    "WindSprite": ("风精灵贴图", "Wind Sprite"),
    "WindRing": ("风环", "Wind Ring"),
    "WindLine": ("风线", "Wind Line"),
    "WindTracker": ("风追踪", "Wind Tracker"),
    "WaterCylinder": ("水柱", "Water Cylinder"),
    "WaterForm": ("水形", "Water Form"),
    "WaterFall": ("瀑布", "Waterfall"),
    "Wave_Distortion": ("波扭曲", "Wave Distortion"),
    "Wave_Light": ("波光", "Wave Light"),
    "Wave_Light_TEMP": ("波光临时", "Wave Light Temp"),
    "FireCylinder": ("火焰圆柱", "Fire Cylinder"),
    "FirePlate": ("火焰光板", "Fire Plate"),
    "FireRing": ("火焰光环", "Fire Ring"),
    "FireLine": ("火焰线", "Fire Line"),
    "fireline": ("火线", "Fireline"),
    "FireVariation": ("火焰变体", "Fire Variation"),
    "EmberVariation": ("余烬变体", "Ember Variation"),
    "SmokeVariation": ("烟变体", "Smoke Variation"),
    "SpitVariation": ("喷吐变体", "Spit Variation"),
    "SplashVariation": ("水花变体", "Splash Variation"),
    "ShockWave": ("冲击波", "Shock Wave"),
    "Shockwave": ("冲击波", "Shockwave"),
    "Shockwave_End": ("冲击波收尾", "Shockwave End"),
    "Bright Sparks": ("明亮火花", "Bright Sparks"),
    "Small Flashes": ("小闪光", "Small Flashes"),
    "Spark Sparkles": ("火花星光", "Spark Sparkles"),
    "Motion Sparks": ("动感火花", "Motion Sparks"),
    "Twinkle Faster": ("加速闪烁", "Twinkle Faster"),
    "LaserCore": ("激光核心", "Laser Core"),
    "LaserHead": ("激光头部", "Laser Head"),
    "LaserParticle": ("激光粒子", "Laser Particle"),
    "LaserTrack": ("激光轨迹", "Laser Track"),
    "Laser Base": ("激光基底", "Laser Base"),
    "FireBall": ("火球", "Fireball"),
    "ShockWaveRing": ("冲击波光环", "Shock Wave Ring"),
    "Shock wave ring": ("冲击波光环", "Shock Wave Ring"),
    "ShockWaveRoll1": ("冲击波滚卷一", "Shock Wave Roll 1"),
    "CosmosSmoke_White": ("宇宙烟尘白", "Cosmos Smoke White"),
    "ReimsMain": ("雷姆斯主体", "Reims Main"),
    "ReimsColor": ("雷姆斯着色", "Reims Color"),
    "HeatWave": ("热浪", "Heat Wave"),
    "FireWork": ("烟花", "Firework"),
    "Poison 2": ("毒二", "Poison 2"),
    "poison": ("毒", "Poison"),
    "random": ("随机", "Random"),
    "random_stop": ("随机停止", "Random Stop"),
    "shield": ("护盾", "Shield"),
    "Top": ("顶部", "Top"),
    "Move": ("移动", "Move"),
    "Grow": ("生长", "Grow"),
    "Hit": ("命中", "Hit"),
    "Hit2": ("命中二", "Hit 2"),
    "Impact1": ("冲击一", "Impact 1"),
    "Aura": ("光环", "Aura"),
    "Dark": ("暗影", "Dark"),
    "Feather": ("羽毛", "Feather"),
    "Halo": ("光晕", "Halo"),
    "Hammer1": ("锤一", "Hammer 1"),
    "Needle": ("针", "Needle"),
    "Needle2": ("针二", "Needle 2"),
    "Photon": ("光子", "Photon"),
    "Ray": ("射线", "Ray"),
    "Ribbon": ("光带", "Ribbon"),
    "Ribbon Outer": ("光带外圈", "Ribbon Outer"),
    "Ring Center": ("光环中心", "Ring Center"),
    "Ring Inner": ("光环内圈", "Ring Inner"),
    "Ring Outer": ("光环外圈", "Ring Outer"),
    "Ring1": ("光环一", "Ring 1"),
    "Ring2": ("光环二", "Ring 2"),
    "Ring3": ("光环三", "Ring 3"),
    "Ringgiza": ("锯齿光环", "Zigzag Ring"),
    "RingGiza": ("锯齿光环", "Zigzag Ring"),
    "Star": ("星", "Star"),
    "Stars": ("群星", "Stars"),
    "star": ("星", "Star"),
    "Splash": ("水花", "Splash"),
    "Sparks": ("火花", "Sparks"),
    "Smoke": ("烟", "Smoke"),
    "Sword": ("剑", "Sword"),
    "Thunder": ("雷", "Thunder"),
    "Thunder01": ("雷一", "Thunder 1"),
    "Thunder10": ("雷十", "Thunder 10"),
    "Water": ("水", "Water"),
    "Wave": ("波", "Wave"),
    "Whirl": ("旋涡", "Whirl"),
    "Wind": ("风", "Wind"),
    "Wind01": ("风一", "Wind 1"),
    "Bloom": ("泛光", "Bloom"),
    "Blur": ("模糊", "Blur"),
    "Fog": ("雾", "Fog"),
    "Energy": ("能量", "Energy"),
    "Shield": ("护盾", "Shield"),
    "Rotation": ("旋转", "Rotation"),
    "Debris": ("碎片", "Debris"),
    "Debris Trail": ("碎片拖尾", "Debris Trail"),
    "Distortion": ("扭曲", "Distortion"),
    "Drill": ("钻击", "Drill"),
    "Laser": ("激光", "Laser"),
    "Light": ("光", "Light"),
    "Line": ("线", "Line"),
    "Particle": ("粒子", "Particle"),
    "Explosion": ("爆炸", "Explosion"),
    "RIng": ("光环", "Ring"),
    "RIng 2": ("光环", "Ring"),
    "リング模様": ("光环花纹", "Ring Pattern"),
    "リング斜め右上": ("斜右上光环", "Ring Top-Right"),
    "リング斜め左上": ("斜左上光环", "Ring Top-Left"),
    "リング柱": ("光环柱", "Ring Pillar"),
    "リング着色": ("光环着色", "Ring Color"),
    "Pillar": ("光柱", "Pillar"),
    "Slash": ("斩击", "Slash"),
    "Fire": ("火焰", "Fire"),
    "Flame": ("烈焰", "Flame"),
    "Glow": ("辉光", "Glow"),
    "Flash": ("闪光", "Flash"),
    "Ring": ("光环", "Ring"),
}

_FULLWIDTH = str.maketrans(
    "０１２３４５６７８９ＡＢＣＤＥＦＧＨＩＪＫＬＭＮＯＰＱＲＳＴＵＶＷＸＹＺａｂｃｄｅｆｇｈｉｊｋｌｍｎｏｐｑｒｓｔｕｖｗｘｙｚ",
    "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz",
)


def _tokenize_case(word: str):
    """英文串按驼峰与数字边界拆成 (kind, text)：'FireVariation10' -> F words + digits。"""
    out = []
    for m in re.finditer(r"[A-Za-z]+|\d+", word):
        seg = m.group(0)
        if seg.isdigit():
            out.append(("num", seg))
        else:
            parts = re.findall(r"[A-Z]+(?=[A-Z][a-z]|$)|[A-Z]?[a-z]+|[A-Z]+", seg)
            for p in parts:
                out.append(("word", p))
    return out


def _compose(base: str):
    """把剥掉末尾序号的基名翻成 (zh_parts, en_parts, 未识别词)；查不到返回 None。"""
    if base.startswith("*"):
        base = base.lstrip("*")
    if base in EXACT:
        z, e = EXACT[base]
        return [z], [e], []
    # 全角字符化半角后再试一次整名表
    norm = unicodedata.normalize("NFKC", base)
    if norm in EXACT:
        z, e = EXACT[norm]
        return [z], [e], []
    if norm in CJK_TERMS and not re.search(r"[A-Za-z0-9_]", norm):
        z, e = CJK_TERMS[norm]
        return [z], [e], []
    zh, en = [], []
    s = norm.replace("_", " ").strip()
    i = 0
    unknown = []
    while i < len(s):
        ch = s[i]
        if ch.isspace():
            i += 1
            continue
        # 英文 / 数字段
        m = re.match(r"[A-Za-z0-9]+", s[i:])
        if m:
            seg = m.group(0)
            i += len(seg)
            for kind, txt in _tokenize_case(seg):
                if kind == "num":
                    n = int(txt)
                    zh.append(cn_num(n))
                    en.append(str(n))
                else:
                    t = ASCII_TERMS.get(txt.lower())
                    if t is None:
                        unknown.append(txt)
                        zh.append("·")
                        en.append(txt.title())
                    else:
                        zh.append(t[0])
                        en.append(t[1])
            continue
        # 日文 / 汉字段：最长词条匹配
        best = None
        for k in range(min(10, len(s) - i), 0, -1):
            sub = s[i:i + k]
            if sub in CJK_TERMS:
                best = sub
                break
        if best is not None:
            z, e = CJK_TERMS[best]
            zh.append(z)
            en.append(e)
            i += len(best)
        else:
            unknown.append(ch)
            zh.append("·")
            en.append("?")
            i += 1
    return zh, en, unknown


def layer_zh_en(raw: str):
    """原始层名 → (中文名, 英文名)。翻不出完整词表时返回 (None, None, 未识别词列表)。"""
    s = unicodedata.normalize("NFKC", raw.strip())
    dup = None
    m = re.match(r"^(.*?)\s+(\d+)$", s)
    if m:
        s = m.group(1)
        dup = int(m.group(2))
    res = _compose(s)
    if res is None:
        return None, None, [raw]
    zh_parts, en_parts, unknown = res
    zh = "".join(zh_parts).strip("·")
    en = " ".join(x for x in en_parts if x and x != "·" and x != "?")
    if dup is not None:
        zh += "·" + cn_num(dup)
        en += " " + str(dup)
    return zh, en, unknown
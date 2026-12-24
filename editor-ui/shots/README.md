# 编辑器验收截图

- 当前版本（v0.74.1 内容拆分深水区）：`s76-*.png`（11 张，均使用隔离 `EDITOR_DATA_DIR` 实拍）
  - `s76-01-crop-quarter-panel.png`：右栏「位置与大小 → 内容拆分」切到四分之一，保留区高亮「左25–50%」，顶栏 chip / 时间线角标 / 摘要三处同步
  - `s76-02-crop-quarter-vpmenu.png`：在视口右键菜单连续切到四分之一（只留右半 → 左25–50%），Toast 同步
  - `s76-03-top-menu.png`：顶栏「内容拆分：左25–50% ▼」下拉菜单（四向裁切 + 还原整张材质）
  - `s76-04-restore-top.png`：从顶栏下拉点「还原整张材质」恢复完整火焰（Toast「已还原整张材质（1 个组件）」）
  - `s76-05-iso-showall.png`：拆出组件后「只保留此组件」，视口顶部常驻橙色「显示全部组件」chip，Toast 指引恢复
  - `s76-06-filter-menu.png`：有隐藏 / 孤立层时，视口右键菜单首项为「显示全部组件（恢复隐藏的层）」
  - `s76-07-restore-chip.png`：点顶部「显示全部组件」后整套火焰恢复，Toast「已恢复显示全部组件」
  - `s76-08-esc-restore.png`：按 Esc 退出孤立 / 隐藏，8 层火焰全部恢复
  - `s76-09-model-load.png`：「导入模型…」加载 `actor_casual_cc0.glb`（11,660 顶点 / 5,776 三角形），舞台自动切「自定义」
  - `s76-10-model-magic.png`：重启后自定义舞台模型仍保留；魔法阵特效下可见人物站在法阵中央
  - `s76-11-stage-combo.png`：舞台下拉 6 个选项（灰模人偶 / 球体 / 平面 / 空舞台 / 自定义 / 半透明），可随时切换
- 上一版本（v0.74.0 发布 / 真机回归 / 视频导出）：`s74-*.png`（14 张，均使用隔离 `EDITOR_DATA_DIR` 重拍）
  - `s74-01-base.png`：默认特效页（火焰选中 · 斜视 18°/24° · 2537 套特效 · FPS 60）
  - `s74-02-blank-click.png`：点击视口空白不误选、不触发特效
  - `s74-03-space-pan.png`：空格+左键拖动平移视角（角度不变、右栏位置仍 0,0）
  - `s74-04-middle-pan.png`：中键拖动平移视角（角度不变、无 Gizmo 误拖）
  - `s74-05-right-rotate.png`：右键拖动旋转视角（-18°/48°，无右键菜单弹出）
  - `s74-06-effect-move.png`：拖动特效本体（Toast 报 X +0.07 m · Z -0.11 m，进入图层面板）
  - `s74-07-effect-scale.png`：拖缩放手柄放大到 ×2.40（Toast + 右栏摘要同步）
  - `s74-08-effect-rotate.png`：拖旋转手柄旋转 +17°（Toast + 右栏摘要同步）
  - `s74-09-content-split.png`：点击「拆分为 8 个图层」后时间线出现 8 个独立片段
  - `s74-10-timeline-scrub.png`：拖动时间线刻度尺移动播放头
  - `s74-11-export-panel.png`：导出面板（MP4/WebM、分辨率、码率、FFmpeg 自动检测）
  - `s74-12-export-mp4.png`：界面导出 MP4 完成（1920×1080 · 6 帧 · 12 fps · 8.0 Mbps · 0.5 MB）
  - `s74-13-export-webm.png`：界面导出 WebM 完成（1280×720 · 4 帧 · 12 fps · 4.0 Mbps · 0.1 MB）
  - `s74-14-scroll120.png`：特效库滚轮 120 格后正常滚动到后段条目（FPS 60 / 内存 128 MB）
- 上一版本（§73 实时着色器）：`s73-*.png`（7 张）
  - `s73-shield.png`：默认打开「相位护盾」着色器分类
  - `s73-portal2.png`：「传送门」实时渲染 + 右栏参数卡展开
  - `s73-solar.png`：「日冕爆发」
  - `s73-lava.png`：「熔岩地脉」正常混合
  - `s73-nebula.png`：「星云涌动」
  - `s73-scroll.png`：列表底部多套着色器缩略图
  - `s73-intensity.png`：强度参数调节
- 历史轮次：`archive/`（318 张，按原始文件名保留；对应记录见 `../README.md` 各轮章节）。

新截图统一先放入本目录；旧轮次截图请归档到 `archive/`，避免根目录继续堆积。调试截图（`_dbg*.png`）不入库。
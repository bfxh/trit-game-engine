//! 第 48 轮：外部特效贴图的后台解码线程 + 像素 LRU 缓存。
//!
//! 之前 `vfx_ext_tex` / `vfx_ext_tex_hi` 在 UI 线程里同步 `decode_texture`（PNG 解码 + 黑底键出），
//! 实测首解中位 0.26 ms、p90 2.2 ms、最慢一张 27 ms——滚动特效库 / 刚选中多层引擎特效 / 拖高光强度时
//! 整窗卡一帧。现在：
//! - UI 线程只查缓存：命中直接画；没命中就丢进后台队列、本帧先不画那一层（或那张缩略图），返回 `None`；
//! - 后台线程按队列顺序解码，写完缓存后 `ctx.request_repaint()` 把画面补上（通常几十毫秒内）；
//! - 解码后的 RGBA 全部加起来 400 MB 左右，这里按字节预算做 LRU（默认 96 MB），不会越滚越大。
//! - 解不开的贴图记进失败表，不反复重试。

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

/// 一张外部贴图的解码结果（RGBA，行优先）。
#[derive(Clone)]
pub struct Pixels {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
    pub nearest: bool,
}

/// 解码后的像素缓存（LRU，按字节预算淘汰最久没用的）。
pub struct PixStore {
    map: HashMap<usize, (Arc<Pixels>, u64)>,
    tick: u64,
    bytes: usize,
    budget: usize,
}

impl PixStore {
    pub fn new(budget: usize) -> Self {
        Self {
            map: HashMap::new(),
            tick: 0,
            bytes: 0,
            budget,
        }
    }

    /// 命中就把它标成「最近用过」并返回；未命中返回 `None`。
    pub fn get(&mut self, idx: usize) -> Option<Arc<Pixels>> {
        let t = self.tick.wrapping_add(1);
        let hit = match self.map.get_mut(&idx) {
            Some((px, tick)) => {
                *tick = t;
                Some(px.clone())
            }
            None => None,
        };
        if hit.is_some() {
            self.tick = t;
        }
        hit
    }

    /// 放进去；超出预算时从最久没用的开始淘汰。单张就超过整个预算的贴图不缓存。
    pub fn insert(&mut self, idx: usize, px: Arc<Pixels>) {
        let bytes = px.px.len();
        if let Some((old, _)) = self.map.remove(&idx) {
            self.bytes -= old.px.len();
        }
        if bytes > self.budget {
            return;
        }
        while self.bytes + bytes > self.budget && !self.map.is_empty() {
            let Some((&old_k, _)) = self.map.iter().min_by_key(|(_, (_, t))| *t) else {
                break;
            };
            if let Some((old, _)) = self.map.remove(&old_k) {
                self.bytes -= old.px.len();
            }
        }
        self.tick = self.tick.wrapping_add(1);
        self.map.insert(idx, (px, self.tick));
        self.bytes += bytes;
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

struct State {
    store: PixStore,
    /// 已经排进队列或正在解的贴图号。
    pending: HashSet<usize>,
    /// 解不开的贴图号（不重试）。
    failed: HashSet<usize>,
    queue: VecDeque<usize>,
    /// 最近一次来查贴图的界面上下文；后台解完用它请求重绘。
    ctx: Option<egui::Context>,
}

struct Shared {
    state: Mutex<State>,
    cv: Condvar,
}

/// 像素缓存预算：96 MB（全部 1046 张合计约 407 MB，常用的一屏卡片 + 主视口远远够放）。
pub const PIX_BUDGET: usize = 96 * 1024 * 1024;
/// 后台队列上限：滚动飞快时旧请求直接丢掉，只留最近要看的。
pub const QUEUE_MAX: usize = 96;

fn shared() -> &'static Arc<Shared> {
    static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();
    SHARED.get_or_init(|| {
        let sh = Arc::new(Shared {
            state: Mutex::new(State {
                store: PixStore::new(PIX_BUDGET),
                pending: HashSet::new(),
                failed: HashSet::new(),
                queue: VecDeque::new(),
                ctx: None,
            }),
            cv: Condvar::new(),
        });
        let for_worker = Arc::clone(&sh);
        let _ = std::thread::Builder::new()
            .name("vfx-tex-decode".into())
            .spawn(move || worker(for_worker));
        sh
    })
}

fn worker(sh: Arc<Shared>) {
    loop {
        let idx = {
            let mut st = sh.state.lock().unwrap();
            loop {
                if let Some(i) = st.queue.pop_front() {
                    break i;
                }
                st = sh.cv.wait(st).unwrap();
            }
        };
        // 锁外解码（PNG 解码 + 黑底键出），不阻塞 UI 线程查缓存
        let decoded = crate::vfx_lib::decode_texture(idx);
        let ctx = {
            let mut st = sh.state.lock().unwrap();
            st.pending.remove(&idx);
            match decoded {
                Some((w, h, px, nearest)) => {
                    st.store.insert(
                        idx,
                        Arc::new(Pixels {
                            w,
                            h,
                            px,
                            nearest,
                        }),
                    );
                }
                None => {
                    st.failed.insert(idx);
                }
            }
            st.ctx.clone()
        };
        if let Some(c) = ctx {
            c.request_repaint();
        }
    }
}

/// 界面线程：取一张已解好的贴图。
/// 命中直接返回 `Some`；还没解好就排进后台队列并返回 `None`（本帧先跳过这一层，解好后自动重绘补上）。
pub fn pixels(ctx: &egui::Context, idx: usize) -> Option<Arc<Pixels>> {
    let sh = shared();
    let mut st = sh.state.lock().unwrap();
    if let Some(px) = st.store.get(idx) {
        return Some(px);
    }
    if st.failed.contains(&idx) {
        return None;
    }
    st.ctx = Some(ctx.clone());
    if !st.pending.contains(&idx) {
        while st.queue.len() >= QUEUE_MAX {
            if let Some(old) = st.queue.pop_front() {
                st.pending.remove(&old);
            }
        }
        st.pending.insert(idx);
        st.queue.push_back(idx);
        sh.cv.notify_one();
    }
    None
}

/// 后台还在排队 / 正在解的贴图数量（导出时用来等贴图就绪再截屏）。
pub fn pending_count() -> usize {
    let sh = shared();
    let st = sh.state.lock().unwrap();
    st.pending.len()
}

/// 同步取一张贴图的像素：已缓存直接给；没有就当场解码并写进缓存（给单测 / 不走界面队列的调用方用）。
#[cfg(test)]
pub fn pixels_blocking(idx: usize) -> Option<Arc<Pixels>> {
    let sh = shared();
    {
        let mut st = sh.state.lock().unwrap();
        if let Some(px) = st.store.get(idx) {
            return Some(px);
        }
        if st.failed.contains(&idx) {
            return None;
        }
    }
    match crate::vfx_lib::decode_texture(idx) {
        Some((w, h, px, nearest)) => {
            let arc = Arc::new(Pixels {
                w,
                h,
                px,
                nearest,
            });
            let mut st = sh.state.lock().unwrap();
            st.store.insert(idx, arc.clone());
            Some(arc)
        }
        None => {
            let mut st = sh.state.lock().unwrap();
            st.failed.insert(idx);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn fake(w: usize, h: usize, fill: u8) -> Arc<Pixels> {
        Arc::new(Pixels {
            w: w as u32,
            h: h as u32,
            px: vec![fill; w * h * 4],
            nearest: false,
        })
    }

    #[test]
    fn pix_store_evicts_least_recently_used() {
        // 预算 300 字节，每张 100 字节 → 最多放 3 张
        let mut s = PixStore::new(300);
        s.insert(1, fake(5, 5, 1));
        s.insert(2, fake(5, 5, 2));
        s.insert(3, fake(5, 5, 3));
        assert_eq!(s.len(), 3);
        assert_eq!(s.bytes(), 300);
        // 用一下 1 号 → 它变成最近用的，2 号变成最久没用的
        assert!(s.get(1).is_some());
        s.insert(4, fake(5, 5, 4));
        assert_eq!(s.len(), 3);
        assert!(s.bytes() <= 300);
        assert!(s.get(2).is_none(), "最久没用的 2 号应被淘汰");
        assert!(s.get(1).is_some());
        assert!(s.get(3).is_some());
        assert!(s.get(4).is_some());
        // 重复插入同一张不重复计字节
        s.insert(4, fake(5, 5, 9));
        assert_eq!(s.len(), 3);
        assert_eq!(s.bytes(), 300);
        assert_eq!(s.get(4).unwrap().px[0], 9);
    }

    #[test]
    fn pix_store_skips_texture_bigger_than_budget() {
        let mut s = PixStore::new(100);
        s.insert(1, fake(10, 10, 1)); // 400 字节 > 100
        assert_eq!(s.len(), 0);
        assert_eq!(s.bytes(), 0);
        s.insert(2, fake(5, 5, 2)); // 100 字节，正好放得下
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn worker_decodes_in_background_and_ui_picks_it_up() {
        // 找一张引擎层用到的贴图号（库里肯定有）
        let lib = crate::vfx_lib::lib();
        let idx = lib
            .effects
            .iter()
            .skip(8)
            .flat_map(|e| e.layers.iter().map(|l| l.tex))
            .next()
            .expect("库里应有引擎层贴图");
        let ctx = egui::Context::default();
        let t0 = Instant::now();
        // 第一次来查：要么别的测试已经解好，要么刚排进队列
        let first = pixels(&ctx, idx);
        if first.is_none() {
            // 等后台线程解好（一般几毫秒）
            let mut got = None;
            while t0.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(2));
                if let Some(p) = pixels(&ctx, idx) {
                    got = Some(p);
                    break;
                }
            }
            let p = got.expect("后台线程 5 秒内应解完一张贴图");
            let (w, h, raw, nearest) = crate::vfx_lib::decode_texture(idx).unwrap();
            assert_eq!((p.w, p.h, p.nearest), (w, h, nearest));
            assert_eq!(p.px.len(), raw.len());
            assert_eq!(p.px, raw);
        }
        // 解好之后必须命中缓存（不再返回 None）
        let a = pixels(&ctx, idx).expect("缓存命中");
        let b = pixels(&ctx, idx).expect("缓存命中");
        assert!(Arc::ptr_eq(&a, &b), "两次应拿到同一份像素");
        // 等队列排空，确认 pending 能回到 0（导出等待逻辑依赖它）
        let mut idle = false;
        for _ in 0..500 {
            if pending_count() == 0 {
                idle = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(idle, "队列应能排空");
    }

    #[test]
    fn bad_texture_is_remembered_as_failed_without_retry() {
        let ctx = egui::Context::default();
        let bad = 9_999_999usize; // 库外编号 → decode_texture 返回 None
        assert!(pixels(&ctx, bad).is_none());
        // 等后台把它记进失败表
        let mut idle = false;
        for _ in 0..500 {
            if pending_count() == 0 {
                idle = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(idle);
        // 之后再来查：直接 None，且不会再排进队列
        assert!(pixels(&ctx, bad).is_none());
        assert_eq!(pending_count(), 0, "失败贴图不应反复重试");
        assert!(pixels_blocking(bad).is_none());
    }
}
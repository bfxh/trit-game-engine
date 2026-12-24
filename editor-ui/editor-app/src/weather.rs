//! v0.94.0 天气系统核心（纯 Rust、无第三方依赖）。
//!
//! 本地数据来源：`D:\KF\BSHSQ-w11b` 天气线（W0–W3.1）——
//! · `crates/vxl-phys-aero/src/weather.rs`：湿空气包、Murphy & Koop (2005) 饱和压、焓 / 定压饱和平衡；
//! · `crates/vxl-phys-aero/src/gust.rs`：时变阵风（正弦 + 1/f 值噪声，同种子同序列）；
//! · `crates/vxl-phys-terrain/src/snow.rs`：高度场积雪层（质量守恒 + 8 邻域 Jacobi 休止角松弛）。
//!
//! 这里把三块按「可复算读数 + 可渲染状态」接进编辑器：
//! 温度 / 湿度 → 湿空气包（相态随 0°C 在雨 / 雨夹雪 / 雪之间切换）；
//! 风速 → 阵风包络；降雪 + 积雪量 → 24×24 积雪层（风吹偏置沉积 + 休止角松弛）→ 渲染侧地表积雪花纹。
//! 默认预设 = 晴（0），关闭天气通道，渲染逐字节不变。

// 完整保留本地天气线移植过来的物理 API（部分仅单测与后续地形 / 载具复用），release 不报 dead_code。
#![allow(dead_code)]

use crate::render3d::RenderSettings;

/// 天气预设（右栏 chips 顺序）。
pub const PRESET_LABELS: [&str; 6] = ["晴", "阴", "雾", "雨", "雪", "暴风雪"];

/// 预设默认值 (天气强度, 风速 m/s, 气温 °C, 地表积雪 0..1)。
pub const PRESET_DEFAULTS: [(f32, f32, f32, f32); 6] = [
    (1.00, 2.0, 18.0, 0.00),
    (0.80, 5.0, 9.0, 0.00),
    (0.80, 1.2, 4.0, 0.00),
    (0.75, 8.5, 13.0, 0.00),
    (0.85, 4.5, -5.0, 0.55),
    (1.25, 21.0, -18.0, 1.00),
];

/// 预设说明（右栏提示）。
pub fn preset_desc(i: usize) -> &'static str {
    match i {
        0 => "晴：无降水、少量薄云；默认档，天气通道关闭、画面逐字节不变。",
        1 => "阴：云量 0.9、弱阵风；天空压暗偏冷，地面无降水。",
        2 => "雾：近饱和湿度 + 低能见度（约百米级），雾色偏灰白。",
        3 => "雨：气温 13°C → 暖雨；铅灰暴雨云 + 密集斜雨丝/近景雨帘 + 积水反光与地面涟漪，迎水面压暗（能见度约 250 m）。",
        4 => "雪：−5°C → 云冰 + 降雪；地面积雪约 10 cm，迎雪面按法线覆盖白色积雪。",
        5 => "暴风雪：−18°C、阵风 ~25 m/s、能见度约 70 m；强吹雪条纹 + 白蒙 + 风吹雪堆（休止角 35°）。",
        _ => "",
    }
}

/// 把预设写入渲染设置：同时保留「天气动画」开关，重置时间相位以便每次切预设从同一帧开始。
pub fn apply_preset(s: &mut RenderSettings, i: usize) {
    let i = i.min(PRESET_LABELS.len() - 1);
    let (intensity, wind, temp_c, snow_cover) = PRESET_DEFAULTS[i];
    s.weather = i as u8;
    s.weather_intensity = intensity;
    s.weather_wind = wind;
    s.weather_temp_c = temp_c;
    s.weather_snow_cover = snow_cover;
    s.weather_time = 0.0;
}

// ───────────────────────────── 湿空气热力学（移植自 BSHSQ-w11b/vxl-phys-aero/src/weather.rs） ─────────────────────────────

const MIN_TEMPERATURE: f32 = 233.15;
const MAX_TEMPERATURE: f32 = 323.15;
const REFERENCE_TEMPERATURE: f32 = 273.15;
const DRY_GAS_CONSTANT: f32 = 287.05;
const VAPOR_GAS_CONSTANT: f32 = 461.5;
const EPSILON: f32 = DRY_GAS_CONSTANT / VAPOR_GAS_CONSTANT;
const LATENT_VAPORIZATION: f32 = 2_501_000.0;
const LATENT_FUSION: f32 = 333_700.0;
/// 休止角松弛的停止阈值（m，0.01 mm 量级）：低于它的超量只是 f32 舍入残差。
const REPOSE_EPS: f32 = 1.0e-5;

/// 各物种质量 / 干空气质量（kg/kg）；不是比湿，也不是 kg/m³。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WaterMixing {
    pub vapor: f32,
    pub cloud_liquid: f32,
    pub cloud_ice: f32,
    pub rain: f32,
}

impl WaterMixing {
    pub fn total(self) -> f32 {
        self.vapor + self.cloud_liquid + self.cloud_ice + self.rain
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeatherError {
    TemperatureOutOfRange,
    PressureOutOfRange,
    InvalidWater,
    InvalidHeat,
    EquilibriumOutOfRange,
}

impl core::fmt::Display for WeatherError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::TemperatureOutOfRange => "temperature must be within 233.15..=323.15 K",
            Self::PressureOutOfRange => "pressure must be within 20000..=110000 Pa",
            Self::InvalidWater => "water must be finite, nonnegative and total <= 0.1 kg/kg dry air",
            Self::InvalidHeat => "heat must be finite",
            Self::EquilibriumOutOfRange => "equilibrium lies outside the supported temperature range",
        })
    }
}

impl std::error::Error for WeatherError {}

/// 温度 K，压力 Pa；组分密度均为 kg/m³，relative_humidity 是水面 e/es（允许 >1）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WeatherSample {
    pub temperature_k: f32,
    pub pressure_pa: f32,
    pub dry_air_density: f32,
    pub vapor_density: f32,
    pub liquid_water_content: f32,
    pub ice_water_content: f32,
    pub rain_water_content: f32,
    pub relative_humidity: f32,
}

/// 湿空气包：温度 / 压力 / 四种水物种混合比；构造即校验物理范围。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MoistParcel {
    temperature_k: f32,
    pressure_pa: f32,
    water: WaterMixing,
}

impl MoistParcel {
    pub fn new(
        temperature_k: f32,
        pressure_pa: f32,
        water: WaterMixing,
    ) -> Result<Self, WeatherError> {
        if !(MIN_TEMPERATURE..=MAX_TEMPERATURE).contains(&temperature_k) {
            return Err(WeatherError::TemperatureOutOfRange);
        }
        if !(20_000.0..=110_000.0).contains(&pressure_pa) {
            return Err(WeatherError::PressureOutOfRange);
        }
        let amounts = [water.vapor, water.cloud_liquid, water.cloud_ice, water.rain];
        if !amounts.iter().all(|q| q.is_finite() && *q >= 0.0) || water.total() > 0.1 {
            return Err(WeatherError::InvalidWater);
        }
        Ok(Self {
            temperature_k,
            pressure_pa,
            water,
        })
    }

    #[allow(dead_code)]
    pub fn temperature_k(&self) -> f32 {
        self.temperature_k
    }

    #[allow(dead_code)]
    pub fn pressure_pa(&self) -> f32 {
        self.pressure_pa
    }

    pub fn water(&self) -> WaterMixing {
        self.water
    }

    /// J/kg 干空气；常比热混合物焓，以 273.15 K 的液水为水物种零点。
    pub fn enthalpy(&self) -> f32 {
        heat_capacity(self.water) * (self.temperature_k - REFERENCE_TEMPERATURE)
            + LATENT_VAPORIZATION * self.water.vapor
            - LATENT_FUSION * self.water.cloud_ice
    }

    /// 外部定压热输入（J/kg 干空气）；失败不修改状态。
    #[allow(dead_code)]
    pub fn add_heat(&mut self, j_per_kg_dry: f32) -> Result<(), WeatherError> {
        if !j_per_kg_dry.is_finite() {
            return Err(WeatherError::InvalidHeat);
        }
        let temperature = self.temperature_k + j_per_kg_dry / heat_capacity(self.water);
        if !(MIN_TEMPERATURE..=MAX_TEMPERATURE).contains(&temperature) {
            return Err(WeatherError::TemperatureOutOfRange);
        }
        self.temperature_k = temperature;
        Ok(())
    }

    /// 定压饱和调整；按 f32 混合比和守恒，返回凝结量（kg/kg 干空气，蒸发为负）；失败不改状态。
    pub fn equilibrate(&mut self) -> Result<f32, WeatherError> {
        let saturated = saturation_mixing(self.temperature_k, self.pressure_pa);
        if (self.water.vapor - saturated).abs() <= 2.0e-5 * saturated
            || (self.water.cloud_liquid == 0.0 && self.water.vapor <= saturated)
        {
            return Ok(0.0);
        }
        let target = self.enthalpy();
        let mut low = MIN_TEMPERATURE;
        let mut high = MAX_TEMPERATURE;
        if self.equilibrium_at(low).enthalpy() > target
            || self.equilibrium_at(high).enthalpy() < target
        {
            return Err(WeatherError::EquilibriumOutOfRange);
        }
        for _ in 0..32 {
            let middle = low + (high - low) * 0.5;
            if self.equilibrium_at(middle).enthalpy() < target {
                low = middle;
            } else {
                high = middle;
            }
        }
        let a = self.equilibrium_at(low);
        let b = self.equilibrium_at(high);
        let mut next = if (a.enthalpy() - target).abs() <= (b.enthalpy() - target).abs() {
            a
        } else {
            b
        };
        // f32 温度间距不能同时精确闭合饱和压与焓；最后按焓投影，饱和残差走固定容差。
        next.temperature_k = REFERENCE_TEMPERATURE
            + (target - LATENT_VAPORIZATION * next.water.vapor
                + LATENT_FUSION * next.water.cloud_ice)
                / heat_capacity(next.water);
        if !(MIN_TEMPERATURE..=MAX_TEMPERATURE).contains(&next.temperature_k) {
            return Err(WeatherError::TemperatureOutOfRange);
        }
        let condensed = next.water.cloud_liquid - self.water.cloud_liquid;
        *self = next;
        Ok(condensed)
    }

    fn equilibrium_at(&self, temperature_k: f32) -> Self {
        let warm_water = self.water.vapor + self.water.cloud_liquid;
        let vapor = warm_water.min(saturation_mixing(temperature_k, self.pressure_pa));
        let liquid = warm_water - vapor;
        // 以较大库存的补量闭合总量，避免重新求和时跨过最大含水量的一个 ULP。
        let vapor = warm_water - liquid;
        Self {
            temperature_k,
            water: WaterMixing {
                vapor,
                cloud_liquid: liquid,
                ..self.water
            },
            ..*self
        }
    }

    pub fn sample(&self) -> WeatherSample {
        let dry_air_density = self.pressure_pa
            / ((DRY_GAS_CONSTANT + VAPOR_GAS_CONSTANT * self.water.vapor) * self.temperature_k);
        let vapor_pressure = self.pressure_pa * self.water.vapor / (EPSILON + self.water.vapor);
        WeatherSample {
            temperature_k: self.temperature_k,
            pressure_pa: self.pressure_pa,
            dry_air_density,
            vapor_density: dry_air_density * self.water.vapor,
            liquid_water_content: dry_air_density * self.water.cloud_liquid,
            ice_water_content: dry_air_density * self.water.cloud_ice,
            rain_water_content: dry_air_density * self.water.rain,
            relative_humidity: vapor_pressure / liquid_saturation_pressure(self.temperature_k),
        }
    }

    /// 均匀云滴段、Q_ext≈2 的无量纲 τ；半径与路程用 m，不包括冰与雨的消光。
    #[allow(dead_code)]
    pub fn liquid_optical_depth(
        &self,
        effective_radius_m: f32,
        distance_m: f32,
    ) -> Result<f32, WeatherError> {
        if !effective_radius_m.is_finite() || effective_radius_m <= 0.0 {
            return Err(WeatherError::InvalidWater);
        }
        if !distance_m.is_finite() || distance_m < 0.0 {
            return Err(WeatherError::InvalidWater);
        }
        if distance_m == 0.0 || self.water.cloud_liquid == 0.0 {
            return Ok(0.0);
        }
        let extinction = 1.5 * self.sample().liquid_water_content / 1000.0 / effective_radius_m;
        Ok(extinction * distance_m)
    }
}

/// Murphy & Koop (2005) 水面饱和压（Pa）；只接受 233.15..=323.15 K。
pub fn saturation_pressure_pa(temperature_k: f32) -> Result<f32, WeatherError> {
    if !(MIN_TEMPERATURE..=MAX_TEMPERATURE).contains(&temperature_k) {
        return Err(WeatherError::TemperatureOutOfRange);
    }
    Ok(liquid_saturation_pressure(temperature_k))
}

fn liquid_saturation_pressure(t: f32) -> f32 {
    // 原式在 273 K 重心化，避免几十量级相减吞掉 f32 的有效位；常数由原式解析求值。
    let delta = t - 273.0;
    let inverse_delta = delta / (273.0 * t);
    let log_ratio = (delta / 273.0).ln_1p();
    let low = -0.152_190_01 + 1331.22 * inverse_delta - 9.44523 * log_ratio + 0.014025 * delta;
    let log_pressure = 6.553_378 + 6763.22 * inverse_delta - 4.21 * log_ratio
        + 0.000367 * delta
        + (0.0415 * (t - 218.8)).tanh() * low;
    log_pressure.exp()
}

fn saturation_mixing(temperature_k: f32, pressure_pa: f32) -> f32 {
    let pressure = liquid_saturation_pressure(temperature_k);
    EPSILON * pressure / (pressure_pa - pressure)
}

fn heat_capacity(water: WaterMixing) -> f32 {
    1004.0
        + 1850.0 * water.vapor
        + 4186.0 * (water.cloud_liquid + water.rain)
        + 2106.0 * water.cloud_ice
}

// ───────────────────────────── 阵风（移植自 BSHSQ-weather/vxl-phys-aero/src/gust.rs） ─────────────────────────────

/// 阵风参数：均匀风 + 正弦阵风 + 1/f 噪声，只调制幅值不改风向；全 0 = 关。
#[derive(Clone, Copy, Debug)]
pub struct WindGust {
    pub sine_amp: f32,
    pub period_s: f32,
    pub phase: f32,
    pub pink_amp: f32,
    pub octaves: u32,
    pub base_cell_s: f32,
    pub seed: u32,
}

#[rustfmt::skip]
impl WindGust {
    pub const OFF: Self = Self { sine_amp: 0.0, period_s: 0.0, phase: 0.0, pink_amp: 0.0, octaves: 0, base_cell_s: 0.0, seed: 0 };
    pub fn sine(amp: f32, period_s: f32, phase: f32) -> Self { Self { sine_amp: amp, period_s, phase, ..Self::OFF } }
    pub fn pink(amp: f32, cell_s: f32, octaves: u32, seed: u32) -> Self { Self { pink_amp: amp, base_cell_s: cell_s, octaves: octaves.min(8), seed, ..Self::OFF } }
    pub fn off(&self) -> bool { self.sine_amp == 0.0 && self.pink_amp == 0.0 }
    pub fn speed_delta_at(&self, t_s: f32) -> f32 {
        if self.off() { return 0.0; }
        let mut d = 0.0f32;
        if self.sine_amp != 0.0 && self.period_s > 0.0 {
            d += self.sine_amp * (core::f32::consts::TAU * t_s / self.period_s + self.phase).sin();
        }
        if self.pink_amp != 0.0 && self.octaves > 0 && self.base_cell_s > 0.0 {
            d += self.pink_amp * pink(t_s / self.base_cell_s, self.octaves, self.seed);
        }
        d
    }
    /// 基准风速叠阵风后夹到非负（m/s）。
    pub fn wind_speed_at(&self, base_speed: f32, t_s: f32) -> f32 {
        let base = if base_speed.is_finite() { base_speed.max(0.0) } else { 0.0 };
        if self.off() { return base; }
        (base + self.speed_delta_at(t_s)).max(0.0)
    }
}

#[inline]
fn hash1(i: i32, seed: u32) -> f32 {
    let mut x = (i as u32).wrapping_mul(0x9E37_79B9) ^ seed;
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    (x >> 8) as f32 / 16_777_216.0
}

#[inline]
fn lattice(u: f32, seed: u32) -> f32 {
    let i = u.floor();
    let f = u - i;
    let s = f * f * (3.0 - 2.0 * f);
    let k = i as i32;
    (hash1(k, seed) + (hash1(k + 1, seed) - hash1(k, seed)) * s) * 2.0 - 1.0
}

/// 1/f 噪声：octave k 频率减半、权重减半；按权重和归一 ⇒ 落在 [-1, 1] 附近。
fn pink(u: f32, octaves: u32, seed: u32) -> f32 {
    let mut sum = 0.0f32;
    let mut norm = 0.0f32;
    for k in 0..octaves {
        let w = 0.5f32.powi(k as i32);
        sum += w * lattice(u / (1u32 << k) as f32, seed ^ k.wrapping_mul(0x85EB_CA6B));
        norm += w;
    }
    if norm > 0.0 {
        sum / norm
    } else {
        0.0
    }
}

// ───────────────────────────── 积雪层（移植自 BSHSQ-w11b/vxl-phys-terrain/src/snow.rs） ─────────────────────────────

const SNOW_NEIGHBORS: [(i32, i32); 8] = [
    (-1, 0),
    (1, 0),
    (0, -1),
    (0, 1),
    (-1, -1),
    (-1, 1),
    (1, -1),
    (1, 1),
];
const RHO_W: f32 = 1000.0;

/// 高度场（m）；`nx`/`nz` 为列数，`spacing` 为列距。
#[derive(Clone, Debug, PartialEq)]
pub struct HeightField {
    pub origin_x: f32,
    pub origin_z: f32,
    pub nx: u32,
    pub nz: u32,
    pub spacing: f32,
    pub heights: Vec<f32>,
}

impl HeightField {
    pub fn flat(nx: u32, nz: u32, spacing: f32, origin_x: f32, origin_z: f32) -> Self {
        Self {
            origin_x,
            origin_z,
            nx,
            nz,
            spacing,
            heights: vec![0.0; (nx as usize) * (nz as usize)],
        }
    }

    pub fn height_ix(&self, ix: usize, iz: usize) -> f32 {
        self.heights[iz * self.nx as usize + ix]
    }
}

/// 一列对 8 个邻居的统计（一次走完，松弛与测量共用）。
#[derive(Default)]
struct EdgeStats {
    violations: usize,
    max_slope: f32,
    worst: f32,
    total: f32,
}

/// 积雪层：高度场上的可堆积层——质量守恒 + 8 邻域 Jacobi 休止角松弛。
#[derive(Debug)]
pub struct SnowLayer {
    origin_x: f32,
    origin_z: f32,
    nx: usize,
    nz: usize,
    spacing: f32,
    base: Vec<f32>,
    depth: Vec<f32>,
    density: f32,
    repose_tan: f32,
    scratch: Vec<f32>,
    surface: HeightField,
}

impl SnowLayer {
    #[allow(dead_code)]
    pub fn new(base: &HeightField, density: f32, repose_deg: f32) -> Self {
        Self::with_repose_tan(base, density, repose_deg.to_radians().tan())
    }

    /// 同 `new`，但直接给 `tanθ`——冻结链上不出现 `tan`（可复现）。
    pub fn with_repose_tan(base: &HeightField, density: f32, repose_tan: f32) -> Self {
        let nx = base.nx as usize;
        let nz = base.nz as usize;
        let heights: Vec<f32> = base.heights.to_vec();
        Self {
            origin_x: base.origin_x,
            origin_z: base.origin_z,
            nx,
            nz,
            spacing: base.spacing,
            base: heights,
            depth: vec![0.0; nx * nz],
            density,
            repose_tan,
            scratch: vec![0.0; nx * nz],
            surface: HeightField {
                origin_x: base.origin_x,
                origin_z: base.origin_z,
                nx: base.nx,
                nz: base.nz,
                spacing: base.spacing,
                heights: base.heights.to_vec(),
            },
        }
    }

    #[allow(dead_code)]
    pub fn area(&self) -> f32 {
        (self.nx * self.nz) as f32 * self.spacing * self.spacing
    }

    pub fn depth_ix(&self, ix: usize, iz: usize) -> f32 {
        self.depth[iz * self.nx + ix]
    }

    pub fn max_depth(&self) -> f32 {
        self.depth.iter().copied().fold(0.0, f32::max)
    }

    pub fn min_depth(&self) -> f32 {
        self.depth.iter().copied().fold(f32::INFINITY, f32::min)
    }

    pub fn total_mass(&self) -> f32 {
        let per_depth = self.spacing * self.spacing * self.density;
        self.depth.iter().sum::<f32>() * per_depth
    }

    pub fn deposit_uniform(&mut self, mass_kg: f32) {
        if mass_kg.is_nan() || mass_kg <= 0.0 {
            return;
        }
        let per_column = mass_kg / (self.nx * self.nz) as f32;
        let dh = per_column / (self.spacing * self.spacing * self.density);
        for d in self.depth.iter_mut() {
            *d += dh;
        }
    }

    /// 按水当量速率（mm/h）沉积 `dt` 秒：质量 `ρ_w·R·A·dt`。
    #[allow(dead_code)]
    pub fn deposit_rate(&mut self, mm_per_h: f32, dt: f32) {
        if mm_per_h.is_nan() || mm_per_h <= 0.0 || dt.is_nan() || dt <= 0.0 {
            return;
        }
        let mass = mm_per_h * 1e-3 / 3600.0 * dt * RHO_W * self.area();
        self.deposit_uniform(mass);
    }

    /// 把 `mass_kg` 压到 `(x, z)` 所在的那一列；层外返回 `false`。
    pub fn deposit_at(&mut self, x: f32, z: f32, mass_kg: f32) -> bool {
        if mass_kg.is_nan() || mass_kg <= 0.0 {
            return false;
        }
        let fx = (x - self.origin_x) / self.spacing;
        let fz = (z - self.origin_z) / self.spacing;
        if fx.is_nan() || fx < 0.0 || fz.is_nan() || fz < 0.0 {
            return false;
        }
        let ix = fx.floor() as usize;
        let iz = fz.floor() as usize;
        if ix >= self.nx || iz >= self.nz {
            return false;
        }
        let dh = mass_kg / (self.spacing * self.spacing * self.density);
        self.depth[iz * self.nx + ix] += dh;
        true
    }

    /// 松弛到不再有可搬运的雪（或跑满 `max_passes` 遍）；返回实际遍数。
    pub fn settle(&mut self, max_passes: usize) -> usize {
        let mut passes = 0;
        while passes < max_passes && self.relax_once() {
            passes += 1;
        }
        passes
    }

    pub fn violations(&self) -> usize {
        let mut n = 0;
        for iz in 0..self.nz {
            for ix in 0..self.nx {
                n += self.column_edges(ix, iz, self.height_ix(ix, iz)).violations;
            }
        }
        n
    }

    /// 实测最陡下坡的 `tan`（休止角 = atan 它）。
    pub fn max_slope_tan(&self) -> f32 {
        let mut worst = 0.0f32;
        for iz in 0..self.nz {
            for ix in 0..self.nx {
                let st = self.column_edges(ix, iz, self.height_ix(ix, iz));
                worst = worst.max(st.max_slope);
            }
        }
        worst
    }

    /// 物化 `base + depth` 并返回高度场视图。
    pub fn surface(&mut self) -> &HeightField {
        for ((h, b), d) in self
            .surface
            .heights
            .iter_mut()
            .zip(self.base.iter())
            .zip(self.depth.iter())
        {
            *h = *b + *d;
        }
        &self.surface
    }

    fn height_ix(&self, ix: usize, iz: usize) -> f32 {
        let i = iz * self.nx + ix;
        self.base[i] + self.depth[i]
    }

    fn dist(&self, dx: i32, dz: i32) -> f32 {
        if dx == 0 || dz == 0 {
            self.spacing
        } else {
            self.spacing * std::f32::consts::SQRT_2
        }
    }

    fn neighbor(&self, ix: usize, iz: usize, dx: i32, dz: i32) -> Option<usize> {
        let jx = ix as i32 + dx;
        let jz = iz as i32 + dz;
        if jx < 0 || jz < 0 {
            return None;
        }
        let (jx, jz) = (jx as usize, jz as usize);
        if jx >= self.nx || jz >= self.nz {
            return None;
        }
        Some(jz * self.nx + jx)
    }

    fn column_edges(&self, ix: usize, iz: usize, hi: f32) -> EdgeStats {
        let mut st = EdgeStats::default();
        for (dx, dz) in SNOW_NEIGHBORS {
            let Some(j) = self.neighbor(ix, iz, dx, dz) else {
                continue;
            };
            let d = self.dist(dx, dz);
            let drop = hi - (self.base[j] + self.depth[j]);
            st.max_slope = st.max_slope.max(drop / d);
            let e = drop - self.repose_tan * d;
            // 休止阈值下的 f32 舍入残差（> 0.01 mm 量级）不算违例，否则松弛会永远停不下来。
            if e > REPOSE_EPS {
                st.violations += 1;
                st.worst = st.worst.max(e);
                st.total += e;
            }
        }
        st
    }

    fn relax_once(&mut self) -> bool {
        for s in self.scratch.iter_mut() {
            *s = 0.0;
        }
        let mut moved = false;
        for iz in 0..self.nz {
            for ix in 0..self.nx {
                moved |= self.relax_column(ix, iz);
            }
        }
        for (d, s) in self.depth.iter_mut().zip(self.scratch.iter()) {
            *d += *s;
        }
        moved
    }

    fn relax_column(&mut self, ix: usize, iz: usize) -> bool {
        let i = iz * self.nx + ix;
        let have = self.depth[i];
        if have.is_nan() || have <= 0.0 {
            return false;
        }
        let hi = self.base[i] + have;
        let st = self.column_edges(ix, iz, hi);
        if st.worst.is_nan() || st.worst <= REPOSE_EPS {
            return false;
        }
        let give = st.worst.min(have);
        self.push_shares(ix, iz, hi, give / st.total);
        self.scratch[i] -= give;
        true
    }

    fn push_shares(&mut self, ix: usize, iz: usize, hi: f32, scale: f32) {
        for (dx, dz) in SNOW_NEIGHBORS {
            let Some(j) = self.neighbor(ix, iz, dx, dz) else {
                continue;
            };
            let e = hi - (self.base[j] + self.depth[j]) - self.repose_tan * self.dist(dx, dz);
            if e > REPOSE_EPS {
                self.scratch[j] += e * scale;
            }
        }
    }
}

// ───────────────────────────── 编辑器天气帧 ─────────────────────────────

/// 降水相态：按近地面气温切换（≤ −0.5°C 雪 / −0.5..1.5°C 雨夹雪 / ≥ 1.5°C 雨）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrecipPhase {
    None,
    Rain,
    Mixed,
    Snow,
}

impl PrecipPhase {
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "无降水",
            Self::Rain => "雨",
            Self::Mixed => "雨夹雪",
            Self::Snow => "雪",
        }
    }
}

/// 24×24 积雪层快照（覆盖场景周围 −30..30 m，列距 2.5 m）。
pub const SNOW_N: usize = 24;
pub const SNOW_SPACING_M: f32 = 2.5;
pub const SNOW_SPAN_M: f32 = SNOW_N as f32 * SNOW_SPACING_M;
pub const SNOW_DENSITY: f32 = 250.0;

#[derive(Clone, Debug, PartialEq)]
pub struct SnowField {
    /// 每列雪厚（cm），行优先 `iz * SNOW_N + ix`。
    pub depth_cm: Vec<f32>,
    pub mean_cm: f32,
    pub max_cm: f32,
    pub slope_tan: f32,
    pub passes: usize,
    pub mass_kg: f32,
}

impl SnowField {
    pub fn empty() -> Self {
        Self {
            depth_cm: vec![0.0; SNOW_N * SNOW_N],
            mean_cm: 0.0,
            max_cm: 0.0,
            slope_tan: 0.0,
            passes: 0,
            mass_kg: 0.0,
        }
    }

    /// 从天气参数生成风吹偏置沉积 + 休止角松弛后的积雪层。
    ///
    /// `snow_cover` 0..1 给基础雪量，`snow_mm_h` 是当前降雪水当量速率（按 1.5 h 累积），
    /// 风越大雪堆越向背风侧偏置；随后 `SnowLayer::settle` 把坡面松弛到 35° 休止角。
    pub fn from_weather(
        snow_cover: f32,
        snow_mm_h: f32,
        wind_mps: f32,
        wind_dir: [f32; 2],
        temp_c: f32,
    ) -> Self {
        let cover = snow_cover.clamp(0.0, 1.0);
        let melt = if temp_c <= 0.0 {
            1.0
        } else {
            (1.0 - (temp_c / 4.0)).clamp(0.0, 1.0)
        };
        let cover = cover * melt;
        if cover <= 0.004 {
            return Self::empty();
        }
        let water_mm = (cover * 45.0 + snow_mm_h.max(0.0) * 1.5).clamp(1.0, 90.0);
        let half = SNOW_SPAN_M * 0.5;
        let mut base = HeightField::flat(
            SNOW_N as u32,
            SNOW_N as u32,
            SNOW_SPACING_M,
            -half,
            -half,
        );
        // 0.08 m 级别的低起伏基底：让积雪层在有地形起伏时也能松弛出雪堆。
        for iz in 0..SNOW_N {
            for ix in 0..SNOW_N {
                let x = -half + (ix as f32 + 0.5) * SNOW_SPACING_M;
                let z = -half + (iz as f32 + 0.5) * SNOW_SPACING_M;
                base.heights[iz * SNOW_N + ix] =
                    0.09 * (x * 0.19).sin() + 0.07 * (z * 0.16 + 0.7).cos();
            }
        }
        let mut layer = SnowLayer::with_repose_tan(&base, SNOW_DENSITY, 0.7002); // 35° 休止角
        let drift = (wind_mps.max(0.0) / 20.0).clamp(0.0, 1.25);
        let dir_len = (wind_dir[0] * wind_dir[0] + wind_dir[1] * wind_dir[1]).sqrt().max(1e-6);
        let wd = [wind_dir[0] / dir_len, wind_dir[1] / dir_len];
        let cell_mass = water_mm * 1e-3 * RHO_W * SNOW_SPACING_M * SNOW_SPACING_M;
        let mut weights = vec![0.0f32; SNOW_N * SNOW_N];
        let mut sum_w = 0.0f32;
        for iz in 0..SNOW_N {
            for ix in 0..SNOW_N {
                let x = -half + (ix as f32 + 0.5) * SNOW_SPACING_M;
                let z = -half + (iz as f32 + 0.5) * SNOW_SPACING_M;
                // 沿风向的驻波（30 m 波长）模拟迎 / 背风雪堆，外加一层小尺度起伏。
                let along = (x * wd[0] + z * wd[1]) / 15.0 * std::f32::consts::PI;
                let w = (1.0
                    + drift * (0.52 * along.cos() + 0.16 * (along * 2.3 + 0.8).sin())
                    + 0.10 * ((x * 0.33 + z * 0.21).sin()))
                .clamp(0.15, 1.9);
                weights[iz * SNOW_N + ix] = w;
                sum_w += w;
            }
        }
        for iz in 0..SNOW_N {
            for ix in 0..SNOW_N {
                let x = -half + (ix as f32 + 0.5) * SNOW_SPACING_M;
                let z = -half + (iz as f32 + 0.5) * SNOW_SPACING_M;
                let m = cell_mass
                    * weights[iz * SNOW_N + ix]
                    / sum_w
                    * (SNOW_N * SNOW_N) as f32;
                layer.deposit_at(x, z, m);
            }
        }
        let passes = layer.settle(96);
        let mut depth_cm = vec![0.0f32; SNOW_N * SNOW_N];
        let mut max_cm = 0.0f32;
        let mut sum = 0.0f32;
        for iz in 0..SNOW_N {
            for ix in 0..SNOW_N {
                let d = layer.depth_ix(ix, iz) * 100.0;
                depth_cm[iz * SNOW_N + ix] = d;
                max_cm = max_cm.max(d);
                sum += d;
            }
        }
        let mean_cm = sum / (SNOW_N * SNOW_N) as f32;
        Self {
            depth_cm,
            mean_cm,
            max_cm,
            slope_tan: layer.max_slope_tan(),
            passes,
            mass_kg: layer.total_mass(),
        }
    }

    /// 双线性采样世界坐标（m）处的雪厚（cm）；场景外取边缘值。
    pub fn sample_cm(&self, x_m: f32, z_m: f32) -> f32 {
        if self.max_cm <= 0.0 {
            return 0.0;
        }
        let half = SNOW_SPAN_M * 0.5;
        let fx = ((x_m + half) / SNOW_SPACING_M - 0.5).clamp(0.0, (SNOW_N - 1) as f32);
        let fz = ((z_m + half) / SNOW_SPACING_M - 0.5).clamp(0.0, (SNOW_N - 1) as f32);
        let ix = fx.floor() as usize;
        let iz = fz.floor() as usize;
        let tx = fx - ix as f32;
        let tz = fz - iz as f32;
        let jx = (ix + 1).min(SNOW_N - 1);
        let jz = (iz + 1).min(SNOW_N - 1);
        let a = self.depth_cm[iz * SNOW_N + ix];
        let b = self.depth_cm[iz * SNOW_N + jx];
        let c = self.depth_cm[jz * SNOW_N + ix];
        let d = self.depth_cm[jz * SNOW_N + jx];
        let top = a + (b - a) * tx;
        let bot = c + (d - c) * tx;
        top + (bot - top) * tz
    }
}

/// 一帧天气的完整物理 / 渲染状态（每帧由 `RenderSettings` 现算；无全局状态）。
#[derive(Clone, Debug)]
pub struct WeatherFrame {
    pub preset: u8,
    pub time_s: f32,
    pub intensity: f32,
    pub temperature_c: f32,
    pub pressure_pa: f32,
    pub humidity: f32,
    pub vapor_g_kg: f32,
    pub vapor_density_g_m3: f32,
    pub cloud_liquid_g_m3: f32,
    pub cloud_ice_g_m3: f32,
    pub cloud_cover: f32,
    pub phase: PrecipPhase,
    pub rain_mm_h: f32,
    pub snow_mm_h: f32,
    pub wind_base_mps: f32,
    pub wind_mps: f32,
    pub gust_delta_mps: f32,
    pub wind_dir: [f32; 2],
    pub visibility_m: f32,
    pub fog_color: [f32; 3],
    pub snow_cover: f32,
    pub wetness: f32,
    pub whiteout: f32,
    pub snow_field: SnowField,
}

impl WeatherFrame {
    /// 由面板设置计算天气帧；预设决定基础云量 / 降水 / 湿度，滑杆可以在此基础上改强度 / 风 / 气温 / 积雪。
    pub fn from_settings(rs: &RenderSettings) -> Self {
        let preset = rs.weather.min(PRESET_LABELS.len() as u8 - 1);
        let intensity = if rs.weather_intensity.is_finite() {
            rs.weather_intensity.clamp(0.05, 1.5)
        } else {
            1.0
        };
        let temp_c = if rs.weather_temp_c.is_finite() {
            rs.weather_temp_c.clamp(-40.0, 40.0)
        } else {
            15.0
        };
        let temp_k = (temp_c + 273.15).clamp(MIN_TEMPERATURE, MAX_TEMPERATURE);
        let pressure_pa = 101_325.0f32;

        let (base_cloud, base_humidity, base_precip) = match preset {
            0 => (0.0, 0.42, 0.0), // 晴：无云量 → 天气通道不启用（逐字节不变）
            1 => (0.88, 0.78, 0.0),  // 阴
            2 => (0.98, 0.99, 0.0),  // 雾
            3 => (1.00, 0.96, 12.0), // 雨：12 mm/h @ intensity 1
            4 => (0.95, 0.90, 6.5),  // 雪：6.5 mm/h 水当量
            5 => (1.00, 0.86, 24.0), // 暴风雪：24 mm/h 水当量
            _ => (0.06, 0.42, 0.0),
        };
        let cloud_cover = (base_cloud
            * if preset == 0 {
                (0.55 + 0.45 * intensity).clamp(0.3, 1.0)
            } else {
                (0.82 + 0.22 * intensity).clamp(0.6, 1.0)
            })
        .clamp(0.0, 1.0);
        let humidity = (base_humidity * (0.92 + 0.08 * intensity)).clamp(0.05, 0.995);
        let precip_mm_h = base_precip * intensity;

        // 湿空气包：饱和混合比 × 相对湿度；云水按云量 / 温度在云液与云冰之间分配。
        let sat = saturation_mixing(temp_k, pressure_pa);
        let vapor = sat * humidity;
        let ice_frac = ((2.0 - temp_c) / 16.0).clamp(0.0, 1.0);
        let qc = if cloud_cover > 0.05 {
            0.0009 * cloud_cover * (0.6 + 0.4 * intensity)
        } else {
            0.0
        };
        let parcel = MoistParcel::new(
            temp_k,
            pressure_pa,
            WaterMixing {
                vapor,
                cloud_liquid: qc * (1.0 - ice_frac),
                cloud_ice: qc * ice_frac,
                rain: 0.0,
            },
        )
        .unwrap_or_else(|_| {
            MoistParcel::new(273.15, pressure_pa, WaterMixing::default())
                .expect("273.15 K / 101325 Pa zero water is valid")
        });
        let sample = parcel.sample();

        let phase = if precip_mm_h <= 0.01 {
            PrecipPhase::None
        } else if temp_c <= -0.5 {
            PrecipPhase::Snow
        } else if temp_c >= 1.5 {
            PrecipPhase::Rain
        } else {
            PrecipPhase::Mixed
        };
        let (rain_mm_h, snow_mm_h) = match phase {
            PrecipPhase::None => (0.0, 0.0),
            PrecipPhase::Rain => (precip_mm_h, 0.0),
            PrecipPhase::Snow => (0.0, precip_mm_h),
            PrecipPhase::Mixed => (precip_mm_h * 0.5, precip_mm_h * 0.5),
        };

        let wind_base = if rs.weather_wind.is_finite() {
            rs.weather_wind.clamp(0.0, 35.0)
        } else {
            0.0
        };
        let wind_dir_raw = [0.918f32, 0.397f32];
        let wind_dir_len = (wind_dir_raw[0] * wind_dir_raw[0] + wind_dir_raw[1] * wind_dir_raw[1]).sqrt();
        let wind_dir = [wind_dir_raw[0] / wind_dir_len, wind_dir_raw[1] / wind_dir_len];
        let gust = WindGust {
            sine_amp: wind_base * 0.10,
            period_s: 3.7,
            phase: 0.4,
            pink_amp: wind_base * 0.30,
            octaves: 4,
            base_cell_s: 1.1,
            seed: 0x5EED_0094,
        };
        let effective_wind = gust.wind_speed_at(wind_base, rs.weather_time.max(0.0));
        let gust_delta = effective_wind - wind_base;

        let (visibility_m, fog_color, whiteout) = match preset {
            0 => (30_000.0, [0.46, 0.51, 0.58], 0.0),
            1 => (
                3_500.0,
                [0.46, 0.50, 0.56],
                (0.04 * intensity).min(0.12),
            ),
            2 => (
                (75.0 / intensity).clamp(25.0, 400.0),
                [0.62, 0.66, 0.70],
                (0.45 * intensity).clamp(0.15, 0.82),
            ),
            3 => (
                (190.0 / intensity).clamp(70.0, 520.0),
                [0.10, 0.12, 0.155], // 暴雨铅蓝灰（线性 HDR）：压暗天空 / 远景，让雨丝 / 涟漪高光显出来
                (0.08 * intensity).clamp(0.03, 0.18),
            ),
            4 => (
                (140.0 / intensity).clamp(45.0, 420.0),
                [0.66, 0.70, 0.78],
                (0.22 * intensity).clamp(0.08, 0.5),
            ),
            5 => (
                (95.0 / intensity).clamp(32.0, 260.0),
                [0.34, 0.39, 0.48], // 风暴铅灰：给迎风白色吹雪 / 雪片留出对比
                (0.58 * intensity).clamp(0.30, 0.9),
            ),
            _ => (30_000.0, [0.46, 0.51, 0.58], 0.0),
        };

        let wetness = match preset {
            3 => (0.92 * intensity).clamp(0.0, 1.0),
            2 => 0.30,
            1 => 0.10,
            _ => {
                if phase == PrecipPhase::Mixed {
                    0.45
                } else if phase == PrecipPhase::Rain {
                    0.7
                } else {
                    0.0
                }
            }
        };
        let snow_cover_base = if rs.weather_snow_cover.is_finite() {
            rs.weather_snow_cover.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let melt = if temp_c <= 0.0 {
            1.0
        } else {
            (1.0 - temp_c / 4.0).clamp(0.0, 1.0)
        };
        let snow_cover = (snow_cover_base * melt).clamp(0.0, 1.0);
        let snow_field = SnowField::from_weather(
            snow_cover,
            snow_mm_h,
            effective_wind,
            wind_dir,
            temp_c,
        );

        Self {
            preset,
            time_s: rs.weather_time.max(0.0),
            intensity,
            temperature_c: temp_c,
            pressure_pa,
            humidity,
            vapor_g_kg: vapor * 1000.0,
            vapor_density_g_m3: sample.vapor_density * 1000.0,
            cloud_liquid_g_m3: sample.liquid_water_content * 1000.0,
            cloud_ice_g_m3: sample.ice_water_content * 1000.0,
            cloud_cover,
            phase,
            rain_mm_h,
            snow_mm_h,
            wind_base_mps: wind_base,
            wind_mps: effective_wind,
            gust_delta_mps: gust_delta,
            wind_dir,
            visibility_m,
            fog_color,
            snow_cover,
            wetness,
            whiteout,
            snow_field,
        }
    }

    /// 天气通道是否需要执行：默认晴（无云 / 无降水 / 无积雪）返回 false，画面逐字节不变。
    pub fn active(&self) -> bool {
        self.preset != 0
            || self.cloud_cover > 0.015
            || self.rain_mm_h > 0.0
            || self.snow_mm_h > 0.0
            || self.snow_cover > 0.002
    }
}

/// 右栏物理读数：把可复算的水汽 / 云水 / 阵风 / 能见度 / 积雪读成一行。
pub fn readout_line(f: &WeatherFrame) -> String {
    format!(
        "物理读数：{:.1} °C · {:.0} hPa · RH {:.0}% · 强度 {:.2} · {} · {} · 雨 {:.1} / 雪 {:.1} mm/h（水当量） · 水汽 {:.2} g/kg / {:.2} g/m³ · 云液 {:.2} / 云冰 {:.2} g/m³ · 风 {:.1}→{:.1} m/s（阵风 {:+.1}） · 能见度 {:.0} m · 积雪 均 {:.1} / 峰 {:.1} cm · 休止角 {:.1}°（{} 遍）",
        f.temperature_c,
        f.pressure_pa / 100.0,
        f.humidity * 100.0,
        f.intensity,
        if f.cloud_cover > 0.8 {
            "阴云"
        } else if f.cloud_cover > 0.3 {
            "多云"
        } else {
            "少云"
        },
        f.phase.label(),
        f.rain_mm_h,
        f.snow_mm_h,
        f.vapor_g_kg,
        f.vapor_density_g_m3,
        f.cloud_liquid_g_m3,
        f.cloud_ice_g_m3,
        f.wind_base_mps,
        f.wind_mps,
        f.gust_delta_mps,
        f.visibility_m,
        f.snow_field.mean_cm,
        f.snow_field.max_cm,
        f.snow_field.slope_tan.atan().to_degrees(),
        f.snow_field.passes,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32, tol: f32) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn s97_saturation_pressure_matches_murphy_koop() {
        // 0°C 水面饱和压约 611.2 Pa；50°C（模型上限 323.15 K）约 12352 Pa。
        let p0 = saturation_pressure_pa(273.15).unwrap();
        assert!(close(p0, 611.2, 1.0), "0°C 饱和压 {p0}");
        let p50 = saturation_pressure_pa(323.15).unwrap();
        assert!(close(p50, 12_352.0, 150.0), "50°C 饱和压 {p50}");
        // 模型只覆盖 233.15..=323.15 K（−40..50°C），之外必须报范围错。
        assert_eq!(
            saturation_pressure_pa(200.0),
            Err(WeatherError::TemperatureOutOfRange)
        );
        assert_eq!(
            saturation_pressure_pa(373.15),
            Err(WeatherError::TemperatureOutOfRange)
        );
    }

    #[test]
    fn s97_moist_parcel_equilibrates_and_conserves_enthalpy() {
        let mut p = MoistParcel::new(
            300.0,
            100_000.0,
            WaterMixing {
                vapor: 0.030,
                cloud_liquid: 0.0,
                cloud_ice: 0.0,
                rain: 0.0,
            },
        )
        .unwrap();
        let h0 = p.enthalpy();
        let total0 = p.water().total();
        let condensed = p.equilibrate().unwrap();
        assert!(condensed > 0.0, "过饱和必须凝结，实际 {condensed}");
        assert!(p.water().vapor < 0.030, "水汽应下降");
        assert!(p.water().cloud_liquid > 0.0, "应生成云液");
        let h1 = p.enthalpy();
        assert!(close(h0, h1, 1.0), "焓守恒 {h0} → {h1}");
        assert!(close(total0, p.water().total(), 1e-5), "总水量守恒");
        let s = p.sample();
        assert!(close(s.relative_humidity, 1.0, 2e-3), "平衡后 RH={}", s.relative_humidity);
        // 非饱和且无云液 → 不凝结、不改状态
        let mut clear = MoistParcel::new(
            280.0,
            100_000.0,
            WaterMixing {
                vapor: 0.002,
                ..Default::default()
            },
        )
        .unwrap();
        let before = clear;
        assert_eq!(clear.equilibrate().unwrap(), 0.0);
        assert_eq!(clear, before);
    }

    #[test]
    fn s97_wind_gust_sine_pink_and_off() {
        assert_eq!(WindGust::OFF.speed_delta_at(12.3), 0.0);
        let sine = WindGust::sine(2.0, 4.0, 0.0);
        assert!(close(sine.speed_delta_at(1.0), 2.0, 1e-4), "四分之一周期应到峰值");
        assert!(close(sine.speed_delta_at(3.0), -2.0, 1e-4), "四分之三周期应到谷值");
        let pink = WindGust::pink(1.5, 1.0, 4, 42);
        let a = pink.speed_delta_at(2.75);
        let b = pink.speed_delta_at(2.75);
        assert_eq!(a, b, "同 seed / 同 t 必须逐位一致");
        assert!(a.abs() <= 1.5 + 1e-5);
        let other = WindGust::pink(1.5, 1.0, 4, 43).speed_delta_at(2.75);
        assert_ne!(a, other, "换 seed 应换序列");
        assert_eq!(pink.wind_speed_at(0.5, 2.75).max(0.0), (0.5 + a).max(0.0));
        assert!(pink.wind_speed_at(0.1, 3.2) >= 0.0, "风速不得为负");
    }

    #[test]
    fn s97_snow_layer_conserves_mass_and_relaxes_to_repose() {
        let base = HeightField::flat(24, 24, 0.25, 0.0, 0.0);
        let mut layer = SnowLayer::with_repose_tan(&base, 250.0, 0.7002);
        assert_eq!(layer.settle(4), 0, "无雪不应搬运");
        assert_eq!(layer.max_depth(), 0.0);
        assert_eq!(layer.min_depth(), 0.0);

        // 均匀沉积对账：质量 = Σ h·spacing²·ρ
        layer.deposit_uniform(30.0);
        let mass = layer.total_mass();
        assert!(close(mass, 30.0, 30.0 * 1e-4), "均匀沉积质量 {mass}");
        // 点源堆积 → 休止角松弛
        let mut pile = SnowLayer::with_repose_tan(&base, 250.0, 0.7002);
        let mut deposited = 0.0f32;
        for _ in 0..12 {
            if pile.deposit_at(3.0, 3.0, 400.0) {
                deposited += 400.0;
            }
        }
        let before = pile.total_mass();
        assert!(close(before, deposited, deposited * 1e-4));
        let passes = pile.settle(400);
        assert!(passes > 4, "点源应发生多遍松弛，实际 {passes}");
        let after = pile.total_mass();
        assert!(
            (after - before).abs() / before < 5e-3,
            "松弛质量守恒 {before} → {after}"
        );
        assert!(pile.min_depth() >= 0.0, "雪厚不得为负");
        let slope_tan = pile.max_slope_tan();
        let deg = slope_tan.atan().to_degrees();
        assert!((29.5..=40.5).contains(&deg), "休止角应落 30°–40°，实际 {deg}°");
        assert_eq!(pile.violations(), 0, "松弛完应无超阈值边");
        let surface = pile.surface().heights.clone();
        for iz in 0..24 {
            for ix in 0..24 {
                let want = base.height_ix(ix, iz) + pile.depth_ix(ix, iz);
                assert_eq!(surface[iz * 24 + ix], want, "surface 必须等于 base + depth");
            }
        }
    }

    #[test]
    fn s97_weather_presets_produce_expected_phases_and_fields() {
        let clear = WeatherFrame::from_settings(&RenderSettings::default());
        assert!(!clear.active(), "默认晴不启用天气通道");
        assert_eq!(clear.phase, PrecipPhase::None);
        assert_eq!(clear.snow_field.max_cm, 0.0);

        let mut rain = RenderSettings::default();
        apply_preset(&mut rain, 3);
        let rf = WeatherFrame::from_settings(&rain);
        assert!(rf.active());
        assert_eq!(rf.phase, PrecipPhase::Rain, "13°C 必须是雨");
        assert!(rf.rain_mm_h > 5.0 && rf.snow_mm_h == 0.0);
        assert!(rf.wetness > 0.5);
        assert!(rf.cloud_liquid_g_m3 > 0.0 && rf.cloud_ice_g_m3 == 0.0);

        let mut snow = RenderSettings::default();
        apply_preset(&mut snow, 4);
        let sf = WeatherFrame::from_settings(&snow);
        assert_eq!(sf.phase, PrecipPhase::Snow);
        assert!(sf.snow_mm_h > 3.0 && sf.rain_mm_h == 0.0);
        assert!(sf.cloud_ice_g_m3 > 0.0, "−5°C 应有云冰");
        assert!(sf.snow_field.mean_cm > 5.0, "积雪均厚 {} cm（峰 {} cm / 质量 {} kg / {} 遍 / 休止角 {}°）", sf.snow_field.mean_cm, sf.snow_field.max_cm, sf.snow_field.mass_kg, sf.snow_field.passes, sf.snow_field.slope_tan.atan().to_degrees());
        assert!(sf.snow_field.max_cm > sf.snow_field.mean_cm);
        let deg = sf.snow_field.slope_tan.atan().to_degrees();
        // 松弛到静止后坡面不得超过休止角（35.6°），也不该被压成完全平板。
        assert!((0.3..=35.6).contains(&deg), "雪堆休止角 {deg}°");
        // 雪厚采样对边界外也应是有限非负值
        for (x, z) in [(0.0, 0.0), (-120.0, 50.0), (12.3, -8.7)] {
            let d = sf.snow_field.sample_cm(x, z);
            assert!(d.is_finite() && d >= 0.0 && d <= sf.snow_field.max_cm + 1e-4);
        }

        let mut blizzard = RenderSettings::default();
        apply_preset(&mut blizzard, 5);
        let bf = WeatherFrame::from_settings(&blizzard);
        assert_eq!(bf.phase, PrecipPhase::Snow);
        assert!(bf.wind_base_mps >= 20.0 && bf.wind_mps > 5.0);
        assert!(bf.gust_delta_mps.abs() > 1e-4, "暴风雪应有阵风调制：{:.3}", bf.gust_delta_mps);
        assert!(bf.visibility_m < sf.visibility_m, "暴风雪能见度必须低于降雪");
        assert!(bf.whiteout > sf.whiteout && bf.whiteout > 0.5);
        assert!(bf.snow_field.mean_cm > sf.snow_field.mean_cm, "暴风雪积雪应更多");
        assert!(bf.snow_mm_h > sf.snow_mm_h);

        let mut fog = RenderSettings::default();
        apply_preset(&mut fog, 2);
        let ff = WeatherFrame::from_settings(&fog);
        assert!(ff.visibility_m < 150.0 && ff.cloud_cover > 0.9);
        assert_eq!(ff.phase, PrecipPhase::None);

        // 气温跨过 0°C：同一个雪预设变暖 → 自动切到雨夹雪 / 雨；变冷 → 雪
        let mut warm = snow.clone();
        warm.weather_temp_c = 12.0;
        let wf = WeatherFrame::from_settings(&warm);
        assert_eq!(wf.phase, PrecipPhase::Rain, "升温应切到雨");
        assert!(wf.rain_mm_h > 0.0 && wf.snow_field.mean_cm == 0.0, "融雪后地表无积雪");
        let mut slush = snow.clone();
        slush.weather_temp_c = 0.5;
        assert_eq!(WeatherFrame::from_settings(&slush).phase, PrecipPhase::Mixed);
        let mut cold = rain.clone();
        cold.weather_temp_c = -10.0;
        assert_eq!(WeatherFrame::from_settings(&cold).phase, PrecipPhase::Snow);
        // 强度与风进物理量
        let mut strong = blizzard.clone();
        strong.weather_intensity = 1.5;
        let st = WeatherFrame::from_settings(&strong);
        assert!(st.snow_mm_h > bf.snow_mm_h && st.visibility_m < bf.visibility_m);
        let mut calm = blizzard.clone();
        calm.weather_wind = 5.0;
        let cf = WeatherFrame::from_settings(&calm);
        assert!(cf.wind_mps < bf.wind_mps && cf.visibility_m >= bf.visibility_m);
    }

    #[test]
    fn s97_preset_apply_and_readout() {
        let mut s = RenderSettings::default();
        apply_preset(&mut s, 5);
        assert_eq!(s.weather, 5);
        assert!(s.weather_snow_cover > 0.9 && s.weather_temp_c < -10.0);
        let f = WeatherFrame::from_settings(&s);
        let line = readout_line(&f);
        assert!(line.contains("雪"), "{line}");
        assert!(line.contains("g/kg") && line.contains("m/s") && line.contains("cm"), "{line}");
        // 时间推进改变阵风与雪层读数（风 / 粒子动画的物理来源）
        let mut t2 = s.clone();
        t2.weather_time = 2.5;
        let f2 = WeatherFrame::from_settings(&t2);
        assert_ne!(f.wind_mps, f2.wind_mps, "阵风应随时间变化");
    }
}
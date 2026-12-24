//! 构建管线：编辑器「构建」命令 → 内核 `trit-assets`（`trit-cook`）真实管线。
//!
//! 每一步都走 `trit_assets::cli::run`，与命令行 `trit-cook <子命令>` 是同一套实现：
//!
//! 1. `cook --project assets/cook.project` —— 导入贴图 / 模型 / 资产清单 → `cooked/store` 缓存 + `manifest.txt`
//! 2. `verify --project …` —— 按清单逐个校验缓存产物（哈希 / 字节数 / 依赖闭包）
//! 3. `validate-scene --project … --scene assets/scenes/*.scene` —— 每个场景校验组件与资源引用
//! 4. 预制体校验 —— `assets/prefabs/*.prefab` 用 `trit_scene::Prefab::from_text` 解析并检查文本上限
//! 5. `bundle --project … --out build/assets.bundle <assets.json 的 guid>` —— 打签名包（传递带上 4 个依赖）
//!
//! 产物落 `50-app/build/assets.bundle`；日志进场景工作区底栏「输出」页（[`BuildLog`]）。
//! 纯函数、不碰 UI：单测可以直接对临时目录跑一遍。

use std::path::{Path, PathBuf};
use std::time::Instant;

use trit_scene::ComponentValue;

/// 构建产物目录（相对 `50-app/`）。
pub const BUILD_DIR: &str = "build";
/// 打出来的资产包文件名。
pub const BUNDLE_FILE: &str = "assets.bundle";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StepState {
    Ok,
    Failed,
    Skipped,
}

use StepState::Skipped;

#[derive(Clone, Debug)]
pub struct BuildStep {
    /// 例如 `cook --project assets/cook.project`
    pub title: String,
    pub state: StepState,
    pub elapsed_ms: u128,
    /// 内核 stdout（逐行）或错误信息
    pub lines: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct BuildLog {
    /// 本地时间 HH:MM:SS
    pub when: String,
    pub steps: Vec<BuildStep>,
    pub ok: bool,
    pub elapsed_ms: u128,
    /// `build/assets.bundle`（相对 `50-app/`）
    pub bundle_rel: Option<String>,
    pub bundle_bytes: u64,
    /// toast / 状态栏一行摘要
    pub summary: String,
}

impl BuildLog {
    pub fn ok_count(&self) -> usize {
        self.steps.iter().filter(|s| s.state == StepState::Ok).count()
    }
}

/// 从 `cook.project` 文本里找 `material-manifest` 资产的 guid —— 打 bundle 的根。
pub fn manifest_root_guid(project_text: &str) -> Option<String> {
    for line in project_text.lines() {
        let mut it = line.split_whitespace();
        if let (Some("asset"), Some(guid), Some("material-manifest")) =
            (it.next(), it.next(), it.next())
        {
            return Some(guid.to_owned());
        }
    }
    None
}

/// 解析 `key=value` 形式的内核 stdout（`verify: assets=5 artifacts=5 total_bytes=…`）。
pub fn kv_u64(line: &str, key: &str) -> Option<u64> {
    for tok in line.split_whitespace() {
        if let Some(v) = tok.strip_prefix(key).and_then(|s| s.strip_prefix('=')) {
            if let Ok(n) = v.parse::<u64>() {
                return Some(n);
            }
        }
    }
    None
}

pub(crate) fn clock_hms() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let s = (secs + 8 * 3600) % 86_400; // 本机 UTC+8
    format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
}

/// 相对 `app_dir` 显示路径（统一 `/`），不在其下就原样显示。
fn rel(app_dir: &Path, p: &Path) -> String {
    let shown = p.strip_prefix(app_dir).unwrap_or(p);
    shown.to_string_lossy().replace('\\', "/")
}

/// 把内核 stdout 里的绝对路径缩成工程内相对路径：`…\50-app\assets\cooked\manifest.txt` → `assets/cooked/manifest.txt`，
/// 路径起点以空格 / `=` / 引号 / 括号 / 逗号 / 分号为界，其余文字保留；统一 `/`。
fn tidy_paths(s: &str) -> String {
    const SEPS: [&str; 2] = ["50-app\\", "50-app/"];
    let mut out = String::new();
    let mut rest = s;
    while let Some((i, sep_len)) = SEPS
        .iter()
        .filter_map(|sep| rest.find(sep).map(|i| (i, sep.len())))
        .min_by_key(|x| x.0)
    {
        let before = &rest[..i];
        let start = before
            .rfind([' ', '=', '"', '\'', '(', ',', ';'])
            .map(|k| k + 1)
            .unwrap_or(0);
        out.push_str(&rest[..start]);
        rest = &rest[i + sep_len..];
    }
    out.push_str(rest);
    out.replace('\\', "/")
}

fn stdout_lines(stdout: &str) -> Vec<String> {
    let v: Vec<String> = stdout
        .lines()
        .map(|l| tidy_paths(l.trim_end()))
        .filter(|l| !l.is_empty())
        .collect();
    v
}

/// 外部导入器帮助程序（PNG / GLB 的严格解析在 `50-app/trit-cook-lssmj` 里，按 TRITIMP1 协议被 trit-cook 拉起）。
pub const IMPORTER_EXE: &str = if cfg!(windows) {
    "trit-cook-lssmj-importer.exe"
} else {
    "trit-cook-lssmj-importer"
};
/// 环境变量：直接指定导入器 exe 的完整路径。
pub const IMPORTER_ENV: &str = "TRIT_COOK_IMPORTER";

/// 找外部导入器：① `TRIT_COOK_IMPORTER` 环境变量 ② 和 editor-app.exe 同目录
/// ③ `<50-app>/tools/` ④ `CARGO_TARGET_DIR` 的 debug / release。
pub fn find_importer(app_dir: &Path) -> Option<PathBuf> {
    if let Ok(p) = std::env::var(IMPORTER_ENV) {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    let mut cands: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            cands.push(dir.join(IMPORTER_EXE));
        }
    }
    cands.push(app_dir.join("tools").join(IMPORTER_EXE));
    if let Ok(td) = std::env::var("CARGO_TARGET_DIR") {
        let td = PathBuf::from(td);
        cands.push(td.join("debug").join(IMPORTER_EXE));
        cands.push(td.join("release").join(IMPORTER_EXE));
    }
    cands.into_iter().find(|p| p.is_file())
}

/// 跑一步内核子命令：`args[0]` 是子命令名，其余原样传给 `trit_assets::cli::run`。
fn cli_step(title: String, args: &[String]) -> BuildStep {
    let t0 = Instant::now();
    let (state, lines) = match trit_assets::cli::run(args) {
        std::result::Result::Ok(o) if o.exit_code == 0 => (StepState::Ok, stdout_lines(&o.stdout)),
        std::result::Result::Ok(o) => {
            let mut ls = stdout_lines(&o.stdout);
            ls.push(format!("退出码 {} · 命令 {}", o.exit_code, tidy_paths(&args.join(" "))));
            (StepState::Failed, ls)
        }
        std::result::Result::Err(e) => (StepState::Failed, vec![tidy_paths(&format!("{}（退出码 {}）", e, e.exit_code()))]),
    };
    BuildStep {
        title,
        state,
        elapsed_ms: t0.elapsed().as_millis(),
        lines,
    }
}

/// 对 `50-app/` 跑一整轮构建。永远返回完整日志（失败也带每步输出），不 panic、不吞错。
pub fn run_build(app_dir: &Path) -> BuildLog {
    let t_all = Instant::now();
    // 规范化成绝对路径（去掉 `..`），内核 stdout 里的路径才能被 tidy_paths 缩成 `assets/…`
    let app_dir_owned = std::fs::canonicalize(app_dir).unwrap_or_else(|_| app_dir.to_path_buf());
    let app_dir = app_dir_owned.as_path();
    let assets = app_dir.join("assets");
    let project = assets.join("cook.project");
    let project_s = project.to_string_lossy().into_owned();
    let proj_rel = rel(app_dir, &project);
    let mut steps: Vec<BuildStep> = Vec::new();

    let fail_summary = |steps: &[BuildStep], t_all: Instant| -> String {
        let k = steps.iter().position(|s| s.state == StepState::Failed).unwrap_or(0) + 1;
        let title = steps
            .get(k - 1)
            .map(|s| s.title.clone())
            .unwrap_or_else(|| "构建".to_owned());
        format!(
            "构建失败 · 第 {} 步 {} · 详见底栏「输出」（{} ms）",
            k,
            title,
            t_all.elapsed().as_millis()
        )
    };

    if !project.is_file() {
        steps.push(BuildStep {
            title: format!("cook --project {proj_rel}"),
            state: StepState::Failed,
            elapsed_ms: 0,
            lines: vec![format!("找不到 {}", project.display())],
        });
        return BuildLog {
            when: clock_hms(),
            ok: false,
            elapsed_ms: t_all.elapsed().as_millis(),
            bundle_rel: None,
            bundle_bytes: 0,
            summary: fail_summary(&steps, t_all),
            steps,
        };
    }

    // ① cook：导入 / 复用缓存，写 manifest（PNG / GLB 走 trit-cook-lssmj-importer 外部导入器）
    let importer = find_importer(app_dir);
    let s = match &importer {
        Some(imp) => {
            let imp_s = imp.to_string_lossy().into_owned();
            cli_step(
                format!("cook --project {proj_rel}（导入器 {IMPORTER_EXE}）"),
                &[
                    "--external-importer".into(),
                    format!("image.png={imp_s}"),
                    "--external-importer".into(),
                    format!("model.glb={imp_s}"),
                    "cook".into(),
                    "--project".into(),
                    project_s.clone(),
                ],
            )
        }
        None => BuildStep {
            title: format!("cook --project {proj_rel}"),
            state: StepState::Failed,
            elapsed_ms: 0,
            lines: vec![
                format!("找不到外部导入器 {IMPORTER_EXE}（image.png / model.glb 的 PNG / GLB 解析在 50-app/trit-cook-lssmj 里）"),
                format!("已找过：{IMPORTER_ENV} 环境变量、editor-app.exe 同目录、{}\\tools\\、CARGO_TARGET_DIR 的 debug/release", app_dir.display()),
                "构建一次：cargo build -p trit-cook-lssmj --bin trit-cook-lssmj-importer（50-app 工作区），或把 exe 放进 50-app/tools/".into(),
            ],
        },
    };
    let cook_ok = s.state == StepState::Ok;
    steps.push(s);

    // ② verify：校验缓存产物
    if cook_ok {
        let s = cli_step(
            format!("verify --project {proj_rel}"),
            &["verify".into(), "--project".into(), project_s.clone()],
        );
        steps.push(s);
    } else {
        steps.push(BuildStep {
            title: format!("verify --project {proj_rel}"),
            state: Skipped,
            elapsed_ms: 0,
            lines: vec!["上一步失败，跳过".into()],
        });
    }
    let ok_so_far = steps.iter().all(|s| s.state == StepState::Ok);

    // ③ 场景校验：解析每个 .scene + 校验 render.asset / asset 引用。
    //    通用 `trit-cook validate-scene` 的数字 id 只认 `asset_id` 产物；本工程的 PNG / GLB 走
    //    LSSMJ 导入器，产出 `texture_id` / `model_id` + assets.json 的 materials[].asset，
    //    所以这里从 verify 过的 RuntimeAssetLibrary 读出同一套映射（材质 → 贴图 → 模型）来校验。
    let mut scenes: Vec<PathBuf> = std::fs::read_dir(assets.join("scenes"))
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| {
                    p.extension()
                        .map(|x| x.eq_ignore_ascii_case("scene"))
                        .unwrap_or(false)
                })
                .collect()
        })
        .unwrap_or_default();
    scenes.sort();
    if !ok_so_far {
        steps.push(BuildStep {
            title: "validate-scene（场景校验）".into(),
            state: Skipped,
            elapsed_ms: 0,
            lines: vec!["前面的步骤失败，跳过".into()],
        });
    } else if scenes.is_empty() {
        steps.push(BuildStep {
            title: "validate-scene（场景校验）".into(),
            state: Skipped,
            elapsed_ms: 0,
            lines: vec!["assets/scenes/ 下没有 .scene".into()],
        });
    } else {
        let cache_root = assets.join("cooked").join("store");
        let manifest_path = assets.join("cooked").join("manifest.txt");
        match SceneIds::load(&cache_root, &manifest_path) {
            std::result::Result::Err(e) => steps.push(BuildStep {
                title: "validate-scene（场景校验）".into(),
                state: StepState::Failed,
                elapsed_ms: 0,
                lines: vec![format!("加载 verify 过的资产库失败：{e}")],
            }),
            std::result::Result::Ok(ids) => {
                for sc in &scenes {
                    let sc_rel = rel(app_dir, sc);
                    let t0 = Instant::now();
                    let (state, lines) = validate_scene_file(&ids, sc, &sc_rel);
                    steps.push(BuildStep {
                        title: format!("validate-scene --scene {sc_rel}"),
                        state,
                        elapsed_ms: t0.elapsed().as_millis(),
                        lines,
                    });
                }
            }
        }
    }
    let ok_so_far = steps.iter().all(|s| s.state != StepState::Failed);

    // ④ 预制体校验：assets/prefabs/*.prefab → trit_scene::Prefab::from_text
    if !ok_so_far {
        steps.push(BuildStep {
            title: "校验预制体 assets/prefabs/*.prefab".into(),
            state: Skipped,
            elapsed_ms: 0,
            lines: vec!["前面的步骤失败，跳过".into()],
        });
    } else {
        let t0 = Instant::now();
        let mut prefabs: Vec<PathBuf> = std::fs::read_dir(assets.join("prefabs"))
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| e.path())
                    .filter(|p| {
                        p.extension()
                            .map(|x| x.eq_ignore_ascii_case("prefab"))
                            .unwrap_or(false)
                    })
                    .collect()
            })
            .unwrap_or_default();
        prefabs.sort();
        let mut lines = Vec::new();
        let mut bad = 0usize;
        let mut total_entities = 0usize;
        for p in &prefabs {
            let name = p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            match std::fs::read_to_string(p)
                .map_err(|e| e.to_string())
                .and_then(|t| trit_scene::Prefab::from_text(&t).map_err(|e| e.to_string()))
            {
                std::result::Result::Ok(pf) => {
                    total_entities += pf.len();
                    lines.push(format!("prefab {} · 名字「{}」· {} 个实体", name, pf.name(), pf.len()));
                }
                std::result::Result::Err(e) => {
                    bad += 1;
                    lines.push(format!("[错误] prefab {name} 解析失败：{e}"));
                }
            }
        }
        if prefabs.is_empty() {
            lines.push("assets/prefabs/ 下还没有预制体（场景树右键「存为预制体…」可创建）".into());
        } else if bad == 0 {
            lines.push(format!("预制体校验通过 · {} 个文件 · 共 {} 个实体", prefabs.len(), total_entities));
        }
        let state = if bad == 0 { StepState::Ok } else { StepState::Failed };
        steps.push(BuildStep {
            title: "校验预制体 assets/prefabs/*.prefab".into(),
            state,
            elapsed_ms: t0.elapsed().as_millis(),
            lines,
        });
    }
    let ok_so_far = steps.iter().all(|s| s.state != StepState::Failed);

    // ⑤ bundle：打签名包到 build/assets.bundle
    let build_dir = app_dir.join(BUILD_DIR);
    let bundle_path = build_dir.join(BUNDLE_FILE);
    let bundle_rel = rel(app_dir, &bundle_path);
    let mut bundle_bytes = 0u64;
    if !ok_so_far {
        steps.push(BuildStep {
            title: format!("bundle --out {bundle_rel}"),
            state: Skipped,
            elapsed_ms: 0,
            lines: vec!["前面的步骤失败，跳过".into()],
        });
    } else {
        let project_text = std::fs::read_to_string(&project).unwrap_or_default();
        match manifest_root_guid(&project_text) {
            None => steps.push(BuildStep {
                title: format!("bundle --out {bundle_rel}"),
                state: StepState::Failed,
                elapsed_ms: 0,
                lines: vec!["cook.project 里没有 material-manifest 资产，不知道拿什么当包根".into()],
            }),
            Some(guid) => {
                if let Err(e) = std::fs::create_dir_all(&build_dir) {
                    steps.push(BuildStep {
                        title: format!("bundle --out {bundle_rel}"),
                        state: StepState::Failed,
                        elapsed_ms: 0,
                        lines: vec![format!("建不了 {}：{e}", build_dir.display())],
                    });
                } else {
                    let s = cli_step(
                        format!("bundle --project {proj_rel} --out {bundle_rel} {guid}"),
                        &[
                            "bundle".into(),
                            "--project".into(),
                            project_s.clone(),
                            "--out".into(),
                            bundle_path.to_string_lossy().into_owned(),
                            guid,
                        ],
                    );
                    if s.state == StepState::Ok {
                        bundle_bytes = std::fs::metadata(&bundle_path).map(|m| m.len()).unwrap_or(0);
                    }
                    steps.push(s);
                }
            }
        }
    }

    let ok = steps.iter().all(|s| s.state == StepState::Ok);
    let summary = if ok {
        let verify_line = steps
            .iter()
            .find(|s| s.title.starts_with("verify"))
            .and_then(|s| s.lines.first())
            .cloned()
            .unwrap_or_default();
        let n_assets = kv_u64(&verify_line, "assets").unwrap_or(0);
        let n_art = kv_u64(&verify_line, "artifacts").unwrap_or(0);
        format!(
            "构建成功 · {} 步通过 · 资产 {n_assets} / 产物 {n_art} · {bundle_rel}（{:.1} KB）· {} ms",
            steps.len(),
            bundle_bytes as f32 / 1024.0,
            t_all.elapsed().as_millis()
        )
    } else {
        fail_summary(&steps, t_all)
    };

    BuildLog {
        when: clock_hms(),
        ok,
        elapsed_ms: t_all.elapsed().as_millis(),
        bundle_rel: if bundle_bytes > 0 { Some(bundle_rel) } else { None },
        bundle_bytes,
        summary,
        steps,
    }
}

/// verify 过的内核资产库 + 场景可用的数字资产 id（LSSMJ 映射：材质 / 贴图 / 模型）。
struct SceneIds {
    lib: trit_assets::RuntimeAssetLibrary,
    ids: std::collections::BTreeSet<u64>,
    n_tex: usize,
    n_model: usize,
    n_mat: usize,
}

impl SceneIds {
    fn load(cache_root: &Path, manifest_path: &Path) -> std::result::Result<Self, String> {
        let lib = trit_assets::RuntimeAssetLibrary::load(cache_root, manifest_path)
            .map_err(|e| e.to_string())?;
        let entries: Vec<(_, Vec<String>)> = lib
            .manifest()
            .entries()
            .map(|e| (e.guid, e.artifacts.iter().map(|a| a.label.clone()).collect()))
            .collect();
        let mut ids = std::collections::BTreeSet::new();
        let (mut n_tex, mut n_model, mut n_mat) = (0usize, 0usize, 0usize);
        for (guid, labels) in entries {
            if labels.iter().any(|l| l == "texture_id") {
                let bytes = lib.artifact(guid, "texture_id").map_err(|e| e.to_string())?;
                if let Some(id) = bytes.and_then(|b| String::from_utf8(b).ok()).and_then(|t| t.trim().parse::<u64>().ok()) {
                    ids.insert(id);
                    n_tex += 1;
                }
            }
            if labels.iter().any(|l| l == "model_id") {
                let bytes = lib.artifact(guid, "model_id").map_err(|e| e.to_string())?;
                if let Some(id) = bytes.and_then(|b| String::from_utf8(b).ok()).and_then(|t| t.trim().parse::<u64>().ok()) {
                    ids.insert(id);
                    n_model += 1;
                }
            }
            if labels.iter().any(|l| l == "manifest") {
                let bytes = lib.artifact(guid, "manifest").map_err(|e| e.to_string())?;
                if let Some(b) = bytes {
                    let v: serde_json::Value =
                        serde_json::from_slice(&b).map_err(|e| format!("assets.json 解析失败：{e}"))?;
                    if let Some(arr) = v.get("materials").and_then(|m| m.as_array()) {
                        for m in arr {
                            if let Some(id) = m.get("asset").and_then(|x| x.as_u64()) {
                                ids.insert(id);
                                n_mat += 1;
                            }
                        }
                    }
                }
            }
        }
        Ok(Self { lib, ids, n_tex, n_model, n_mat })
    }

    fn is_canonical_u64(t: &str) -> bool {
        !t.is_empty()
            && t.bytes().all(|b| b.is_ascii_digit())
            && (t == "0" || !t.starts_with('0'))
            && t.parse::<u64>().is_ok()
    }

    /// 一个引用值哪里不对；`None` = 解析成功。
    fn check(&self, val: &ComponentValue) -> Option<String> {
        match val {
            ComponentValue::Int(v) => {
                if *v <= 0 {
                    Some(format!("non-positive numeric asset id {v}"))
                } else if self.ids.contains(&(*v as u64)) {
                    None
                } else {
                    Some(format!("unknown numeric asset id {v}"))
                }
            }
            ComponentValue::Text(t) => {
                if let std::result::Result::Ok(g) = t.parse() {
                    if self.lib.contains(g) {
                        None
                    } else {
                        Some(format!("unknown guid {t}"))
                    }
                } else if Self::is_canonical_u64(t) {
                    let v: u64 = t.parse().unwrap_or(0);
                    if v == 0 {
                        Some("non-positive numeric asset id 0".into())
                    } else if self.ids.contains(&v) {
                        None
                    } else {
                        Some(format!("unknown numeric asset id {v}"))
                    }
                } else {
                    Some(format!("invalid asset reference text {t:?}"))
                }
            }
            other => Some(format!("invalid asset reference type {}", other.kind())),
        }
    }
}

fn validate_scene_file(ids: &SceneIds, path: &Path, sc_rel: &str) -> (StepState, Vec<String>) {
    let text = match std::fs::read_to_string(path) {
        std::result::Result::Ok(t) => t,
        std::result::Result::Err(e) => return (StepState::Failed, vec![format!("读不了 {sc_rel}：{e}")]),
    };
    let scene = match trit_scene::Scene::from_text(&text) {
        std::result::Result::Ok(s) => s,
        std::result::Result::Err(e) => return (StepState::Failed, vec![format!("{sc_rel} 场景解析失败：{e}")]),
    };
    let n_entities = scene.entities().len();
    let mut checked = 0usize;
    let mut issues = Vec::new();
    for ent in scene.iter_entities() {
        for comp in ["render.asset", "asset"] {
            let Some(val) = ent.component(comp) else { continue };
            checked += 1;
            if let Some(problem) = ids.check(val) {
                issues.push(format!(
                    "scene asset issue: entity={} component={comp} problem={problem}",
                    ent.id()
                ));
            }
        }
    }
    if issues.is_empty() {
        (
            StepState::Ok,
            vec![
                format!(
                    "数字 id 映射（LSSMJ）：材质 {} · 贴图 {} · 模型 {} → 共 {} 个可用 id",
                    ids.n_mat, ids.n_tex, ids.n_model, ids.ids.len()
                ),
                format!("validate-scene: ok entities={n_entities} asset_refs={checked}"),
            ],
        )
    } else {
        issues.push(format!(
            "validate-scene: failed entities={n_entities} asset_refs={checked} issues={}",
            issues.len()
        ));
        (StepState::Failed, issues)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
    }

    #[test]
    fn manifest_root_guid_reads_material_manifest_asset() {
        let t = "trit-cook-project 1\nasset 1111 image.png \"a.png\"\nasset 5555 material-manifest \"assets.json\"\nend\n";
        assert_eq!(manifest_root_guid(t).as_deref(), Some("5555"));
        assert_eq!(manifest_root_guid("asset 1111 image.png \"a.png\"\n"), None);
    }

    #[test]
    fn kv_u64_parses_verify_line() {
        let l = "verify: assets=5 artifacts=5 total_bytes=12345";
        assert_eq!(kv_u64(l, "assets"), Some(5));
        assert_eq!(kv_u64(l, "artifacts"), Some(5));
        assert_eq!(kv_u64(l, "total_bytes"), Some(12345));
        assert_eq!(kv_u64(l, "nope"), None);
    }

    #[test]
    fn real_project_build_runs_cook_verify_validate_and_bundle() {
        let dir = app_dir();
        let log = run_build(&dir);
        assert!(
            log.ok,
            "构建应成功：{}\n{}",
            log.summary,
            log.steps
                .iter()
                .map(|s| format!("{:?} {}\n  {}", s.state, s.title, s.lines.join("\n  ")))
                .collect::<Vec<_>>()
                .join("\n")
        );
        // cook / verify / 两个场景 / 预制体 / bundle
        assert!(log.steps.iter().any(|s| s.title.starts_with("cook ")));
        assert!(log.steps.iter().any(|s| s.title.starts_with("verify ")));
        assert_eq!(
            log.steps.iter().filter(|s| s.title.starts_with("validate-scene ")).count(),
            2
        );
        assert!(log.steps.iter().any(|s| s.title.starts_with("bundle ")));
        let n = log.steps.len();
        assert_eq!(log.ok_count(), n);
        let b = log.bundle_rel.clone().expect("应产出 bundle");
        assert!(b.ends_with("build/assets.bundle"));
        let meta = std::fs::metadata(dir.join(&b)).expect("bundle 文件应在盘上");
        assert!(meta.len() > 64);
        assert_eq!(log.bundle_bytes, meta.len());
        assert!(log.summary.starts_with("构建成功"), "{}", log.summary);
        // verify 行里能读到 5 个资产
        let v = log.steps.iter().find(|s| s.title.starts_with("verify ")).unwrap();
        assert_eq!(kv_u64(&v.lines[0], "assets"), Some(5));

        // 场景校验：两个场景都走完，引用全部命中 LSSMJ 数字 id 映射
        let sc: Vec<_> = log
            .steps
            .iter()
            .filter(|s| s.title.starts_with("validate-scene "))
            .collect();
        assert_eq!(sc.len(), 2);
        for (file, e, r) in [
            ("assets/scenes/crystal_run.scene", 17, 15),
            ("assets/scenes/crystal_slice.scene", 20, 18),
        ] {
            let s = sc
                .iter()
                .find(|s| s.title.ends_with(file))
                .unwrap_or_else(|| panic!("缺 {file} 的校验步骤"));
            assert_eq!(s.state, StepState::Ok, "{:?}", s.lines);
            let want = format!("validate-scene: ok entities={e} asset_refs={r}");
            assert!(s.lines.iter().any(|l| *l == want), "{:?}", s.lines);
        }
        let ids = SceneIds::load(&dir.join("assets/cooked/store"), &dir.join("assets/cooked/manifest.txt"))
            .expect("verify 过的资产库应能加载");
        assert_eq!((ids.n_tex, ids.n_model, ids.n_mat), (3, 1, 10));
        assert_eq!(ids.check(&ComponentValue::Int(10)), None);
        assert_eq!(ids.check(&ComponentValue::Int(3)), None);
        assert_eq!(
            ids.check(&ComponentValue::Int(99)).as_deref(),
            Some("unknown numeric asset id 99")
        );
        assert_eq!(
            ids.check(&ComponentValue::Int(0)).as_deref(),
            Some("non-positive numeric asset id 0")
        );
        assert!(ids.check(&ComponentValue::Text("blob".into())).is_some());
    }

    #[test]
    fn missing_project_fails_softly() {
        let tmp = std::env::temp_dir().join(format!("trit-build-miss-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        let log = run_build(&tmp);
        assert!(!log.ok);
        assert_eq!(log.steps.len(), 1);
        assert_eq!(log.steps[0].state, StepState::Failed);
        assert!(log.summary.starts_with("构建失败"));
        assert!(log.bundle_rel.is_none());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
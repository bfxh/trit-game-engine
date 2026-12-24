//! v0.78.0：无窗口后端 CLI（`引擎编辑器.exe --backend <子命令>`）。
//!
//! 引擎壳强制前后端分离：窗口（egui）只是前端；本文件是后端入口之一，
//! **不进 GUI、不打开工程文件** 也能跑（只按需加载当前命令用到的内核模块）。

use editor_core::assetlib::{self, LibRegistry};
use editor_core::shell::{self, GameRules, ModuleLoad};
use std::path::PathBuf;

/// 如果命令行带 `--backend`，跑完后端命令并返回退出码；否则返回 `None` 继续进 GUI。
pub fn maybe_run() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let pos = args.iter().position(|a| a == "--backend")?;
    let rest = &args[pos + 1..];
    Some(run(rest))
}

fn libraries_path() -> PathBuf {
    crate::persist::data_dir().join("libraries.toml")
}

fn print_help() {
    println!("TRIT 引擎后端（无窗口 · 前后端分离）");
    println!("用法：引擎编辑器.exe --backend <子命令> [参数]");
    println!();
    println!("  version                       只打印版本");
    println!("  stats                         只加载特效库模块：特效 / 贴图数量");
    println!("  rules                         打印引擎壳与游戏默认约束");
    println!("  modules                       打印内核模块清单（前后端 / 常驻或按需）");
    println!("  search <关键词>               在特效库里搜（中文名 / 英文名 / key）");
    println!("  import <路径> [路径…]         扫描文件夹 / 文件并登记为外部素材库（libraries.toml）");
    println!("  libs                          列出已登记的外部素材库");
    println!("  check <名字> <组件数> <字段数> 按禁止上帝对象规则自检一个实体 / 脚本");
    println!("  mapgen [种子] [尺寸px] [风格] [out.png]  程序化生成地图 PNG（island/continents/mountains/archipelago）");
    println!();
    println!("示例：");
    println!("  引擎编辑器.exe --backend stats");
    println!("  引擎编辑器.exe --backend search 火焰");
    println!("  引擎编辑器.exe --backend import D:\\assets\\mixamo_pack");
    println!("  引擎编辑器.exe --backend check 总控 15 24");
    println!("  引擎编辑器.exe --backend mapgen 20261224 256 island D:\\tmp\\island.png");
}

/// 执行一条后端命令，返回进程退出码。
pub fn run(args: &[String]) -> i32 {
    let cmd = args.first().map(|s| s.as_str()).unwrap_or("help");
    match cmd {
        "help" | "--help" | "-h" => {
            print_help();
            0
        }
        "version" => {
            println!("TRIT 引擎后端 v{}", env!("CARGO_PKG_VERSION"));
            0
        }
        "stats" => {
            let lib = crate::vfx_lib::lib();
            println!(
                "TRIT 引擎后端 v{}（无窗口 · 未打开工程文件）",
                env!("CARGO_PKG_VERSION")
            );
            println!(
                "已按需加载：特效库模块 → {} 套外部特效 · {} 张贴图",
                lib.effects.len(),
                lib.textures.len()
            );
            println!(
                "引擎壳：ENGINE_FORCES_FRONT_BACK_SPLIT = {}",
                shell::ENGINE_FORCES_FRONT_BACK_SPLIT
            );
            println!("游戏默认约束：{}", GameRules::default().summary());
            0
        }
        "rules" => {
            let r = GameRules::default();
            println!(
                "引擎壳（锁定）：前后端分离 = {}（不可关闭）",
                shell::ENGINE_FORCES_FRONT_BACK_SPLIT
            );
            println!("游戏工程默认：{}", r.summary());
            println!(
                "禁止上帝对象：单实体组件 ≤ {} · 单脚本字段 ≤ {}（超限判违规）",
                r.max_entity_components, r.max_script_fields
            );
            println!("内核模块：{} 个（--backend modules 查看）", shell::MODULES.len());
            0
        }
        "modules" => {
            for m in shell::MODULES {
                println!(
                    "{:<8} {:<10} {:<22} {:<4} {}",
                    m.key,
                    m.label,
                    m.side,
                    match m.load {
                        ModuleLoad::Eager => "常驻",
                        ModuleLoad::Lazy => "按需",
                    },
                    m.note
                );
            }
            0
        }
        "search" => {
            let q = args[1..].join(" ");
            let q = q.trim().to_lowercase();
            if q.is_empty() {
                eprintln!("用法：--backend search <关键词>");
                return 2;
            }
            let lib = crate::vfx_lib::lib();
            let mut hit = 0usize;
            for e in &lib.effects {
                if e.zh.to_lowercase().contains(&q)
                    || e.en.to_lowercase().contains(&q)
                    || e.key.to_lowercase().contains(&q)
                    || e.name.to_lowercase().contains(&q)
                {
                    if hit < 20 {
                        println!("{} · {} · {}", e.zh, e.en, e.key);
                    }
                    hit += 1;
                }
            }
            println!("命中 {} 套（显示前 {} 条）", hit, hit.min(20));
            0
        }
        "import" => {
            if args.len() < 2 {
                eprintln!("用法：--backend import <路径> [路径…]");
                return 2;
            }
            let path = libraries_path();
            let mut reg = LibRegistry::load(&path);
            let mut code = 0;
            for raw in &args[1..] {
                match assetlib::scan_path(std::path::Path::new(raw)) {
                    Ok(lib) => {
                        let added = reg.add(lib.name.clone(), lib.path.clone());
                        println!(
                            "{}「{}」：{} 个文件（{}）→ {}",
                            if added { "已登记" } else { "已存在" },
                            lib.name,
                            lib.total_files,
                            lib.summary(),
                            lib.path
                        );
                        if added {
                            println!("  → {}", path.display());
                        }
                    }
                    Err(e) => {
                        eprintln!("登记失败：{e}");
                        code = 1;
                    }
                }
            }
            if let Err(e) = reg.save(&path) {
                eprintln!("写入 libraries.toml 失败：{e}");
                return 1;
            }
            code
        }
        "libs" => {
            let reg = LibRegistry::load(&libraries_path());
            if reg.libraries.is_empty() {
                println!("（还没有外部素材库 · 用 --backend import <路径> 或 GUI 拖入）");
            } else {
                for l in &reg.libraries {
                    println!("{} · {}", l.name, l.path);
                }
                println!("共 {} 个素材库（{}）", reg.libraries.len(), libraries_path().display());
            }
            0
        }
        "check" => {
            if args.len() < 4 {
                eprintln!("用法：--backend check <名字> <组件数> <字段数>");
                return 2;
            }
            let name = &args[1];
            let comps: usize = args[2].parse().unwrap_or(0);
            let fields: usize = args[3].parse().unwrap_or(0);
            let rules = GameRules::default();
            let v = rules.check_entity(name, comps, fields);
            if v.is_empty() {
                println!("✓ 通过（{}：{} 组件 / {} 字段）", name, comps, fields);
                0
            } else {
                for m in &v {
                    println!("⚠ {m}");
                }
                1
            }
        }
        "mapgen" => {
            use editor_core::mapgen::{self, MapGenParams, MapStyle};
            let seed: u32 = args
                .get(1)
                .and_then(|s| s.parse().ok())
                .unwrap_or(20261224);
            let size: u32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(256);
            let style_raw = args.get(3).map(|s| s.as_str()).unwrap_or("island");
            let style = MapStyle::from_key(style_raw)
                .or_else(|| MapStyle::ALL.iter().copied().find(|s| s.label() == style_raw))
                .unwrap_or(MapStyle::Island);
            let params = MapGenParams {
                seed,
                size,
                style,
                ..Default::default()
            }
            .sanitized();
            let data = mapgen::generate(&params);
            let rgba = data.rgba();
            let out = args
                .get(4)
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    crate::persist::data_dir()
                        .join("maps")
                        .join(format!("map_{}_{}_{}.png", style.key(), params.seed, data.w))
                });
            if let Some(parent) = out.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            match image::save_buffer(&out, &rgba, data.w, data.h, image::ColorType::Rgba8) {
                Ok(_) => {
                    let (lo, hi) = data.range();
                    println!(
                        "已生成地图：{}（{}×{} · {} · 种子 {} · 陆地 {:.0}% · 高度 {:.2}–{:.2}）",
                        out.display(),
                        data.w,
                        data.h,
                        style.label(),
                        params.seed,
                        data.land_ratio() * 100.0,
                        lo,
                        hi
                    );
                    0
                }
                Err(e) => {
                    eprintln!("写出地图失败：{e}");
                    1
                }
            }
        }
        other => {
            eprintln!("未知后端命令：{other}");
            print_help();
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn s81_backend_rules_and_check_exit_codes() {
        assert_eq!(run(&["version".into()]), 0);
        assert_eq!(run(&["rules".into()]), 0);
        assert_eq!(run(&["modules".into()]), 0);
        assert_eq!(run(&["check".into(), "玩家".into(), "4".into(), "8".into()]), 0);
        assert_eq!(
            run(&["check".into(), "总控".into(), "15".into(), "24".into()]),
            1
        );
        assert_eq!(run(&["nope".into()]), 2);
    }
}
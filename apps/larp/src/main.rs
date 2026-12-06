//! `larp`: the command-line front end.
//!
//! Every command reads the user's own files and writes only to stdout or to
//! the user's cache directory (outside the repository).

mod agility;
mod census;
mod inspect;
mod run;
mod shader;
mod translate;

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};

#[derive(Parser)]
#[command(
    name = "larp",
    version,
    about = "Substien compatibility-layer source preview"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Summarise one PE image: headers, sections, imports, TLS, build id.
    Inspect {
        file: PathBuf,
        /// List every imported function.
        #[arg(long)]
        imports: bool,
        /// List every exported function.
        #[arg(long)]
        exports: bool,
    },
    /// Aggregate the imports of every PE image under the given paths and
    /// show which ones our runtime covers. Defaults to the game directory
    /// (`LARP_GAME_DIR`).
    Census {
        paths: Vec<PathBuf>,
        /// Do not count host pass-through as covered.
        #[arg(long)]
        strict: bool,
        /// List every missing `dll!function`, most used first.
        #[arg(long)]
        missing: bool,
    },
    /// List the `dll!export` pairs an import library describes.
    LibExports {
        lib: PathBuf,
        /// List every export, not just per-DLL counts.
        #[arg(long)]
        list: bool,
    },
    /// Find shader containers in files or directories (also inside engine
    /// archives, if uncompressed) and report their layout.
    ShaderInfo {
        paths: Vec<PathBuf>,
        /// Print one line per container found.
        #[arg(long)]
        verbose: bool,
        /// Also list the decoded native instructions (implies --verbose).
        #[arg(long)]
        disasm: bool,
    },
    /// Run every shader found (containers, SGD5 files) through the
    /// translator and report what it cannot handle yet.
    Translate {
        paths: Vec<PathBuf>,
        /// Check emitted DXIL with dxil.dll's validator (`LARP_DXIL`,
        /// else the newest Windows SDK's).
        #[arg(long)]
        validate: bool,
        /// Also create a host D3D12 pipeline for each emitted shader.
        #[arg(long)]
        pipelines: bool,
        /// Print one line per program and outcome.
        #[arg(long)]
        list: bool,
        /// Worker threads (default: every logical core).
        #[arg(long)]
        jobs: Option<usize>,
    },
    /// Prepare, map and bind a title executable for inspection.
    Run {
        exe: PathBuf,
        /// What unimplemented imports do when called.
        #[arg(long, value_enum, default_value_t = Unimplemented::Trap)]
        unimplemented: Unimplemented,
        /// Disable host pass-through (everything must be implemented by us).
        #[arg(long)]
        strict: bool,
        /// Reserved for runtime builds; unavailable in this source preview.
        #[arg(long)]
        execute: bool,
        /// The console model the title sees (device type, memory).
        #[arg(long, value_enum, default_value_t = Console::SeriesX)]
        console: Console,
        /// The title's budget for streamed memory (texture levels and
        /// geometry) in MB, in place of the one it sets for the console it
        /// sees: for a card with less memory than that console. Lower
        /// only; the title drops levels to fit.
        #[arg(long, value_name = "MB")]
        stream_budget: Option<u64>,
        /// The budget of the card's memory the layer goes by, in MB, in
        /// place of the system's where it is lower: for a card other
        /// programs share, or to run as a smaller card.
        #[arg(long, value_name = "MB")]
        card_budget: Option<u64>,
        /// Arguments for the title, after `--` (it reads the whole command
        /// line; a title that relaunches itself passes some).
        #[arg(last = true)]
        title_args: Vec<String>,
    },
    /// Show the paths the environment gives (`LARP_GAME_DIR`,
    /// `LARP_CACHE_DIR`, `LARP_DATA_DIR`) and check them.
    Config,
    /// Compile previously requested pipelines on the host GPU without running the title.
    Warm {
        /// Use only pipelines already recorded in this profile.
        #[arg(long, required = true)]
        used: bool,
        /// The console model used by Run for this profile.
        #[arg(long, value_enum, default_value_t = Console::SeriesX)]
        console: Console,
        /// Card memory budget in MiB, as for Run.
        #[arg(long, value_name = "MB")]
        card_budget: Option<u64>,
    },
    /// Inspect recorded pipeline warmup inputs without starting the GPU.
    WarmupCoverage {
        /// LARP cache root containing the pipelines directory.
        #[arg(long, value_name = "DIR")]
        cache_dir: Option<PathBuf>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Unimplemented {
    Trap,
    Zero,
}

#[derive(Clone, Copy, ValueEnum)]
enum Console {
    SeriesX,
    SeriesS,
}

fn main() -> Result<()> {
    // Sub Launch forwards build settings with a VICTORY_ prefix. Keep this
    // bridge scoped to the explicit comparison profile and this process.
    for name in [
        "DATA_DIR", "CACHE_DIR", "RESOLUTION", "UPSCALER", "UPSCALER_SCALE",
        "FRAME_GENERATION", "DLSS_PATH", "BCPACK_TABLES", "D3D12_DRED", "SKIN_ORDER",
        "PIPELINE_WAIT_PRESENTED", "TEXTURE_UPLOAD_BUDGET_MS", "KEEP_DRAWN_PIPELINES",
        "PIPELINE_RECORD_USED",
    ] {
        if let Some(value) = std::env::var_os(format!("VICTORY_CNF_{name}")) {
            // SAFETY: this runs before tracing or worker threads start.
            unsafe { std::env::set_var(format!("LARP_{name}"), value) };
        }
    }
    if let Some(value) = std::env::var_os("VICTORY_CNF_DROP_DXIL") {
        // SAFETY: this runs before tracing or worker threads start.
        unsafe { std::env::set_var("SUBSTIEN_DROP_DXIL", value) };
    }
    larp_core::logging::init();
    larp_tracy::thread_name("larp-main");
    larp_tracy::wait_for_profiler();
    let cli = Cli::parse();
    match cli.command {
        Command::Inspect {
            file,
            imports,
            exports,
        } => inspect::run(&file, imports, exports),
        Command::Census {
            paths,
            strict,
            missing,
        } => census::run(paths, strict, missing),
        Command::LibExports { lib, list } => inspect::lib_exports(&lib, list),
        Command::ShaderInfo {
            paths,
            verbose,
            disasm,
        } => shader::run(paths, verbose || disasm, disasm),
        Command::Translate {
            paths,
            validate,
            pipelines,
            list,
            jobs,
        } => {
            // `LARP_VIEW_LIMIT=<null slot>`: translate as on a host whose view heap is capped
            // there, with the end of the title's slots that follows from it.
            if let Some(n) = std::env::var("LARP_VIEW_LIMIT").ok().and_then(|v| v.parse().ok()) {
                larp_hle::translate_as_host(n);
            }
            translate::run(paths, validate, pipelines, list, jobs)
        }
        Command::Run {
            exe,
            unimplemented,
            strict,
            execute,
            console,
            stream_budget,
            card_budget,
            title_args,
        } => run::run(&exe, unimplemented, strict, execute, console, stream_budget, card_budget, &title_args),
        Command::Config => show_config(),
        Command::Warm { used, console, card_budget } => {
            anyhow::ensure!(used, "select a warmup workload with --used");
            warm(console, card_budget)
        }
        Command::WarmupCoverage { cache_dir } => warmup_coverage(cache_dir),
    }
}

#[test]
fn warm_cli_requires_the_previous_use_workload() {
    assert!(Cli::try_parse_from(["larp", "warm"]).is_err());
    let cli = Cli::try_parse_from(["larp", "warm", "--used", "--console", "series-s", "--card-budget", "4096"]).unwrap();
    assert!(matches!(cli.command, Command::Warm { used: true, console: Console::SeriesS, card_budget: Some(4096) }));
}

fn warm(console: Console, card_budget: Option<u64>) -> Result<()> {
    let cfg = larp_core::Config::load()?;
    larp_core::ensure_outside_repo(&cfg.cache_dir.join("pipelines"))?;
    larp_core::ensure_outside_repo(&cfg.cache_dir.join("shaders"))?;
    larp_hle::console::set(match console {
        Console::SeriesX => larp_hle::console::Console::SeriesX,
        Console::SeriesS => larp_hle::console::Console::SeriesS,
    });
    let budget = card_budget.map(|mb| mb.checked_mul(1 << 20)
        .context("card budget in MiB is too large")).transpose()?;
    larp_hle::cardmem::ask(budget);
    let report = larp_hle::modules::d3d12x::warm_used(&cfg.cache_dir)?;
    let status = if report.requested == 0 {
        "empty"
    } else if report.ready == report.requested && report.blobs_unavailable == 0 && report.write_failed == 0 {
        "complete"
    } else {
        "partial"
    };
    println!(
        "warm status={status} requested={} attempted={} ready={} failed={} unavailable={} blob_hits={} compiled={} saved={} blobs_unavailable={} write_failed={}",
        report.requested, report.attempted, report.ready, report.attempted - report.ready,
        report.requested - report.attempted, report.blob_hits, report.compiled, report.saved,
        report.blobs_unavailable, report.write_failed,
    );
    Ok(())
}

fn warmup_coverage(cache_dir: Option<PathBuf>) -> Result<()> {
    use larp_hle::modules::d3d12x::{WarmupCatalogue, inspect_warmup};

    fn catalogue(state: &WarmupCatalogue) -> String {
        match state {
            WarmupCatalogue::Missing => "missing".to_owned(),
            WarmupCatalogue::Empty => "empty".to_owned(),
            WarmupCatalogue::Unrecognized => "unrecognized or incomplete header".to_owned(),
            WarmupCatalogue::Read { trailing_bytes: 0 } => "read".to_owned(),
            WarmupCatalogue::Read { trailing_bytes } => format!("read ({trailing_bytes} unread tail bytes)"),
        }
    }

    let cache_dir = match cache_dir {
        Some(dir) => dir,
        None => larp_core::Config::load()?.cache_dir,
    };
    let dir = cache_dir.join("pipelines");
    let coverage = inspect_warmup(&dir).with_context(|| format!("reading pipeline catalogues in {}", dir.display()))?;
    println!("Pipeline cache: {}", dir.display());
    println!("Recipe catalogue: {}", catalogue(&coverage.recipes));
    println!("Shader catalogue: {}", catalogue(&coverage.shaders));
    let recipes = coverage.available + coverage.missing_shaders + coverage.no_shader_keys;
    println!("Recipe records: {recipes}");
    println!("Recipe records with all shader keys present: {}", coverage.available);
    println!("Recipe records missing shader keys: {}", coverage.missing_shaders);
    println!("Recipe records without shader references: {}", coverage.no_shader_keys);
    println!("Stored shader keys: {}", coverage.stored_shader_keys);
    println!("Warmup attempts, ready pipelines and refusals: unknown from these catalogues");
    Ok(())
}

fn show_config() -> Result<()> {
    let cfg = larp_core::Config::load()?;
    let game = match &cfg.game_dir {
        Some(p) if p.exists() => format!("{}", p.display()),
        Some(p) => format!("{}  (does not exist)", p.display()),
        None => "(not set)".to_owned(),
    };
    println!("game_dir    : {game}");
    println!("cache_dir   : {}", cfg.cache_dir.display());
    println!("data_dir    : {}", cfg.data_dir.display());
    for p in cfg.game_dir.iter().chain([&cfg.cache_dir, &cfg.data_dir]) {
        if let Err(e) = larp_core::ensure_outside_repo(p) {
            println!("POLICY VIOLATION: {e}");
        }
    }
    Ok(())
}

/// Paths given on the command line, or the game directory (`LARP_GAME_DIR`).
pub(crate) fn default_paths(paths: Vec<PathBuf>) -> Result<Vec<PathBuf>> {
    if !paths.is_empty() {
        return Ok(paths);
    }
    let game = larp_core::Config::load()?.game_dir;
    anyhow::ensure!(game.is_some(), "no paths given and LARP_GAME_DIR is not set");
    Ok(game.into_iter().collect())
}

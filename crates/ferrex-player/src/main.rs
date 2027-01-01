// Release builds on Windows are GUI programs: no console window opens beside the player. Their
// output still reaches a parent's redirected handles, as the test VM collects it.
#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

#[cfg(all(
    feature = "webos",
    target_os = "linux",
    not(feature = "desktop-integration")
))]
fn main() -> ferrex_player_app::Result {
    #[cfg(feature = "tv-shell-qa")]
    return ferrex_player_app::webos_check::launch(webos_main);
    #[cfg(not(feature = "tv-shell-qa"))]
    webos_main()
}

#[cfg(all(
    feature = "webos",
    target_os = "linux",
    not(feature = "desktop-integration")
))]
fn webos_main() -> ferrex_player_app::Result {
    use ferrex_player_app::{AppConfig, init_runtime_hooks, run_with_config};
    let home = match ferrex_player_app::initialize_webos() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("Ferrex could not open its private TV profile: {error}");
            std::process::exit(1);
        }
    };
    // SAFETY: this is the native process entry, before SDL, the logger,
    // the runtime or any worker threads. Preserve the Wayland runtime dir.
    unsafe {
        std::env::set_var("HOME", home);
        std::env::set_var("XDG_CONFIG_HOME", home.join("config"));
        std::env::set_var("XDG_DATA_HOME", home.join("data"));
        std::env::set_var("XDG_STATE_HOME", home.join("state"));
        std::env::set_var("XDG_CACHE_HOME", home.join("cache"));
        std::env::set_var("TOKIO_WORKER_THREADS", "2");
        std::env::set_var("RAYON_NUM_THREADS", "2");
    }
    init_runtime_hooks();
    run_with_config(AppConfig::from_environment().with_tenfoot_mode(true))
}

#[cfg(not(all(
    feature = "webos",
    target_os = "linux",
    not(feature = "desktop-integration")
)))]
use ferrex_player_app::screenshot::{self, CommandOutcome};

#[cfg(not(all(
    feature = "webos",
    target_os = "linux",
    not(feature = "desktop-integration")
)))]
fn main() -> ferrex_player_app::Result {
    match screenshot::run_command_from_args(std::env::args_os()) {
        Ok(CommandOutcome::NotScreenshot) => ferrex_player_app::run(),
        Ok(CommandOutcome::HelpRequested) => {
            println!("{}", screenshot::HELP);
            Ok(())
        }
        Ok(CommandOutcome::ListedScenarios(scenarios)) => {
            println!("available screenshot scenarios:");
            for scenario in scenarios {
                println!("  {:<24} {}", scenario.name, scenario.description);
            }
            Ok(())
        }
        Ok(CommandOutcome::ListedVisualQaMatrix(cases)) => {
            println!("detail typography visual QA matrix:");
            for case in cases {
                println!(
                    "  {:<28} {:<32} {:<10} {}",
                    case.id, case.preset, case.viewport, case.review_focus
                );
            }
            Ok(())
        }
        Ok(CommandOutcome::Captured(output)) => {
            println!(
                "captured screenshot: {} (metadata: {})",
                output.png_path.display(),
                output.metadata_path.display()
            );
            Ok(())
        }
        Ok(CommandOutcome::CapturedVisualQaMatrix(output)) => {
            println!(
                "captured detail typography matrix: {} screenshots (manifest: {})",
                output.captures.len(),
                output.manifest_path.display()
            );
            Ok(())
        }
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2);
        }
    }
}

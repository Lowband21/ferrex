// Release builds on Windows are GUI programs: no console window opens beside the player. Their
// output still reaches a parent's redirected handles, as the test VM collects it.
#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

use ferrex_player_app::screenshot::{self, CommandOutcome};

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

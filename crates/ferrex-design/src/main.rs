use ferrex_design::{
    DesignBundle, DesignError, DesignManifest, Platform, Result, StoryContract,
    codegen::{self, GenRequest},
    publication::write_json_atomic,
    publish,
};
use std::{
    env,
    path::{Path, PathBuf},
};

const USAGE: &str = "Usage:\n  ferrex-design validate BUNDLE.json [MANIFEST.json STORY.json...]\n  ferrex-design export BUNDLE.json PLATFORM OUTPUT.json\n  ferrex-design publish BUNDLE.json MANIFEST.json PREVIEW_DIR STORY.json...\n  ferrex-design gen-tokens BUNDLE.json --lang rust|kotlin|swift --platform P [--platform P]... [--include NAME]... [--package PKG] OUTPUT\n  ferrex-design gen-tokens --check GENERATED...\nPlatforms: desktop, desktop_tenfoot, android_mobile, android_tv, ios\nPaths are relative to the repository root (the working directory).\nPublication validates all platforms and stories before advancing current.json.";

fn main() {
    if let Err(error) = run() {
        eprintln!("ferrex-design: {error}");
        std::process::exit(1);
    }
}
fn run() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "--help" | "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    match args[0].as_str() {
        "validate" if args.len() == 2 || args.len() >= 3 => {
            let bundle = DesignBundle::load(&args[1])?;
            if args.len() >= 3 {
                let manifest = DesignManifest::load(&args[2])?;
                let stories = load_stories(&args[3..])?;
                manifest.validate(&bundle, &stories)?;
                for property in &manifest.unsupported_properties {
                    eprintln!("excluded fast-path property: {property}");
                }
            }
            println!(
                "valid design bundle {} ({} platforms)",
                bundle.revision,
                Platform::ALL.len()
            );
        }
        "export" if args.len() == 4 => {
            let bundle = DesignBundle::load(&args[1])?;
            let platform: Platform = args[2].parse()?;
            write_json_atomic(
                PathBuf::from(&args[3]),
                &bundle.resolve(platform)?,
            )?;
            println!(
                "exported {} revision {}",
                platform.as_str(),
                bundle.revision
            );
        }
        "publish" if args.len() >= 4 => {
            let bundle = DesignBundle::load(&args[1])?;
            let manifest = DesignManifest::load(&args[2])?;
            let stories = load_stories(&args[4..])?;
            let current = publish(&args[3], &bundle, &manifest, &stories)?;
            println!(
                "published revision {} at {}/current.json",
                current.revision, args[3]
            );
            for property in &manifest.unsupported_properties {
                eprintln!("excluded fast-path property: {property}");
            }
        }
        "gen-tokens" if args.len() >= 3 && args[1] == "--check" => {
            for output in &args[2..] {
                codegen::check(Path::new("."), output)?;
                println!("current {output}");
            }
        }
        "gen-tokens" if args.len() > 1 => {
            let request = GenRequest::parse(&args[1..])?;
            codegen::generate(Path::new("."), &request)?;
            println!("generated {}", request.output);
        }
        _ => return Err(DesignError(USAGE.into())),
    }
    Ok(())
}
fn load_stories(paths: &[String]) -> Result<Vec<StoryContract>> {
    paths.iter().map(StoryContract::load).collect()
}

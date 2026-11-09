//! Token generator contracts: committed outputs stay current, and values that
//! differ between platforms are scoped per platform instead of shared.

use ferrex_design::{
    DesignBundle, Platform,
    codegen::{self, GenRequest},
};
use std::path::Path;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
/// Every committed `gen-tokens` output; each header records its arguments.
const GENERATED: [&str; 3] = [
    "crates/ferrex-player-ui/src/infra/design_tokens/generated.rs",
    "mobile/android/app/src/main/kotlin/com/ferrex/android/ui/theme/generated/FerrexTokens.kt",
    "mobile/ios/Generated/FerrexTokens.swift",
];

#[test]
fn committed_token_constants_are_current() {
    for output in GENERATED {
        codegen::check(Path::new(ROOT), output).unwrap();
    }
}

#[test]
fn shipped_bundle_resolves_on_every_platform_including_ios() {
    let bundle =
        DesignBundle::load(Path::new(ROOT).join("design/tokens/shipped.json"))
            .unwrap();
    assert!(Platform::ALL.contains(&Platform::Ios));
    for platform in Platform::ALL {
        bundle.resolve(platform).unwrap();
    }
}

#[test]
fn values_that_differ_between_platforms_are_never_shared() {
    let bundle: DesignBundle = serde_json::from_value(serde_json::json!({
        "schema_version": 1, "revision": "codegen-test",
        "source": {"kind": "test", "reference": "test", "revision": "1"},
        "tokens": {
            "poster.width": {"$type": "dimension", "$value": {"value": 180, "unit": "logical"}},
            "space.sm": {"$type": "dimension", "$value": {"value": 8, "unit": "logical"}},
            "color.accent": {"$type": "color", "$value": "#85C6C880"}
        },
        "platform_overrides": {"android_tv": {
            "poster.width": {"$type": "dimension", "$value": {"value": 190, "unit": "logical"}}
        }}
    }))
    .unwrap();
    let args: Vec<String> = "bundle.json --lang kotlin --platform android_mobile --platform android_tv --package p out.kt"
        .split(' ')
        .map(Into::into)
        .collect();
    let text =
        codegen::render(&bundle, &GenRequest::parse(&args).unwrap()).unwrap();
    let top = text.split("object AndroidMobile").next().unwrap();
    assert!(top.contains("const val SpaceSm: Float = 8.0f"));
    assert!(
        top.contains("const val ColorAccent: Long = 0x8085C6C8"),
        "ARGB order"
    );
    assert!(
        !top.contains("PosterWidth: Float"),
        "a differing value is never shared"
    );
    assert!(text.contains("object AndroidMobile {\n        /** `poster.width` */\n        const val PosterWidth: Float = 180.0f"));
    assert!(text.contains("object AndroidTv {\n        /** `poster.width` */\n        const val PosterWidth: Float = 190.0f"));
    assert!(text.contains("const val PosterWidth: String = \"poster.width\""));
    let include = |item: &str| {
        let mut args = args.clone();
        args.splice(1..1, ["--include".to_owned(), item.to_owned()]);
        codegen::render(&bundle, &GenRequest::parse(&args).unwrap())
    };
    assert!(include("space").unwrap().contains("SpaceSm"));
    assert!(!include("space").unwrap().contains("ColorAccent"));
    assert!(
        include("space.s").is_err(),
        "a prefix matches whole name segments only"
    );
}

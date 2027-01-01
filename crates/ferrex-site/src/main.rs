//! Static publisher for ferrexmedia.org. Only the files listed below ship.

mod film;
mod home;
mod setup;
mod shell;

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use dioxus::prelude::*;
use shell::{Page, Site};

const BRAND: &[&str] =
    &["ferrex-dark.svg", "ferrex-mark.svg", "ferrex-mark-dark.svg"];
// Use the project's own illustrations and sample console in both tours.
const README_ART: &[&str] = &["console.webp", "direct.svg"];
const ASSETS: &[&str] = &[
    "site.css",
    "picks.svg",
    "scene.js",
    "inter.woff2",
    "OFL.txt",
    "together-960.webp",
    "together-1600.webp",
    "together-2400.webp",
    "countertop-480.webp",
    "countertop-816.webp",
    "countertop-1200.webp",
    "devices.webp",
    "paired.webp",
    "resume.webp",
    "lineup.webp",
    "connections.webp",
    "harbour.webp",
    "ticket.webp",
    "question.webp",
    "devices-4k.webp",
    "paired-4k.webp",
    "resume-4k.webp",
    "lineup-4k.webp",
    "connections-4k.webp",
    "harbour-4k.webp",
    "question-4k.webp",
    "ticket-4k.webp",
    "party-wide.webp",
    "party-tall.webp",
    "share.jpg",
];

fn render(page: Page) -> String {
    let mut dom = VirtualDom::new_with_props(Site, shell::SiteProps { page });
    dom.rebuild_in_place();
    format!(
        "<!doctype html>\n<html lang=\"en\">{}</html>\n",
        dioxus_ssr::render(&dom)
    )
}

fn publish(out: &Path) -> io::Result<()> {
    let package = Path::new(env!("CARGO_MANIFEST_DIR"));
    let assets = package.join("assets");
    let brand = package.join("../../design/assets/brand");
    let dest = out.join("assets");
    fs::create_dir_all(&dest)?;
    for file in BRAND {
        fs::copy(brand.join(file), dest.join(file))?;
    }
    let tour = package.join("../../docs/readme");
    for file in README_ART {
        fs::copy(tour.join(file), dest.join(file))?;
    }
    for file in ASSETS.iter().map(|s| s.to_string()).chain(film::files()) {
        fs::copy(assets.join(&file), dest.join(&file)).map_err(|err| {
            let help = if file.ends_with(".mp4") || file.ends_with(".webm") {
                " Run just site-build to stage the film."
            } else {
                ""
            };
            io::Error::new(err.kind(), format!("asset {file}: {err}.{help}"))
        })?;
    }
    for (page, path) in [
        (Page::Home, "index.html"),
        (Page::Setup, "get-started/index.html"),
        (Page::Missing, "404.html"),
    ] {
        let target = out.join(path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(target, render(page))?;
    }
    fs::write(out.join("_headers"), include_str!("../pages/_headers"))?;
    fs::write(out.join("_redirects"), include_str!("../pages/_redirects"))?;
    fs::write(
        out.join("robots.txt"),
        "User-agent: *\nAllow: /\nSitemap: https://ferrexmedia.org/sitemap.xml\n",
    )?;
    fs::write(
        out.join("sitemap.xml"),
        concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
            "<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n",
            "<url><loc>https://ferrexmedia.org/</loc></url>\n",
            "<url><loc>https://ferrexmedia.org/get-started/</loc></url>\n",
            "</urlset>\n",
        ),
    )
}

fn main() -> io::Result<()> {
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("dist");
    // This directory is generated. A renamed asset must not survive a rebuild.
    if out.try_exists()? {
        fs::remove_dir_all(&out)?;
    }
    publish(&out)?;
    println!("Built Ferrex in {}", out.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_exposes_the_whole_product_without_a_client_runtime() {
        let html = render(Page::Home);
        assert!(html.starts_with("<!doctype html>"));
        for section in [
            "devices",
            "channels",
            "connections",
            "story",
            "watch-party",
            "away",
            "server",
        ] {
            assert!(html.contains(&format!("id=\"{section}\"")));
        }
        assert!(html.contains("href=\"/get-started/\""));
        assert!(html.contains("countertop-816.webp"));
        assert!(html.contains("together-1600.webp"));
        assert!(html.contains("/assets/harbour.webp"));
        assert!(html.contains("Denis Villeneuve"));
        assert!(html.contains("Amy Adams"));
        assert!(html.contains("116 min"));
        assert!(html.contains("/assets/console.webp"));
        assert!(html.contains("/assets/direct.svg"));
        assert_eq!(
            html.matches("href=\"/assets/ferrex-quartet-wide.mp4\"")
                .count(),
            3
        );
        assert!(html.contains("See you at eight · 1:02"));
        assert!(html.contains("ferrex-quartet-wide.en.vtt"));
        assert!(!html.contains("both-wide"));
        assert!(!html.contains("autoplay"));
    }

    #[test]
    fn setup_supports_both_entry_points() {
        let html = render(Page::Setup);
        for id in ["host", "connect", "players"] {
            assert!(html.contains(&format!("id=\"{id}\"")));
        }
        assert!(html.contains("read-only"));
        assert!(html.contains(shell::RELEASES));
        assert_eq!(html.matches("data-package=").count(), 8);
        assert!(html.contains("ferrex-webos.json"));
        assert!(html.contains("ferrex-player-webos-arm.ipk"));
        assert!(html.contains("/start/lg-tv/"));
        assert!(!html.contains("releases/download/"));
        assert!(html.contains("https://ferrexmedia.org/get-started/"));
    }

    #[test]
    fn error_page_can_return_to_the_root_from_any_depth() {
        let html = render(Page::Missing);
        assert!(html.contains("noindex"));
        assert!(html.contains("href=\"/\""));
        assert!(!html.contains("rel=\"canonical\""));
    }
}

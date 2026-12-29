use super::*;

#[test]
fn catalog_profile_addresses_preserve_uncertain_labels_for_review() {
    use EpisodeAddress::*;
    for (name, season, expected) in [
        (
            "[Group] Canal S02 - 03v2 [1080p].mkv",
            None,
            Some(Numbered {
                season: 2,
                first: 3,
                last: 3,
            }),
        ),
        (
            "[Group] Canal - 013v2 [HEVC].mkv",
            None,
            Some(Absolute { number: 13 }),
        ),
        (
            "Canal/Season 2/03.mkv",
            Some(2),
            Some(Numbered {
                season: 2,
                first: 3,
                last: 3,
            }),
        ),
        (
            "Canal 第２期 第０３話.mkv",
            None,
            Some(Numbered {
                season: 2,
                first: 3,
                last: 3,
            }),
        ),
        ("Canal 第１３話.mkv", None, Some(Absolute { number: 13 })),
        (
            "Canal 2x03-04.mkv",
            None,
            Some(Numbered {
                season: 2,
                first: 3,
                last: 4,
            }),
        ),
        ("Canal - 012.5.mkv", None, None),
        ("Canal OVA 2.mkv", None, None),
        ("Canal - 002-003.mkv", None, None),
        ("Canal [1080p][x265][1234ABCD].mkv", None, None),
    ] {
        assert_eq!(
            profile_address(Path::new(name), season),
            expected,
            "{name}"
        );
    }
}

#[test]
fn catalog_release_name_matrix() {
    // Generated labels exercise formats, not a real-world accuracy sample.
    // Keep the number schedule independent of the title and encoding.
    let mut total = 0;
    for i in 1..=100 {
        let season = (i % 4) + 1;
        let ep = (i * 7) % 23 + 1;
        let s = ep.to_string();
        let a = i.to_string();
        let frac = format!("{ep}.5");
        let double = format!("{}-{}", ep, ep + 1);
        let episodes = [
            (
                format!("[Grp] Harbor - {i:03}v2 [HEVC][A0BB34D4].mkv"),
                "Harbor",
                1,
                a.as_str(),
            ),
            (
                format!("Harbor/Season {season}/{ep:02} - Start.mp4"),
                "Harbor",
                season,
                s.as_str(),
            ),
            (
                format!("[Desk] Harbor S{season:02} - {ep:02} [1080p].mkv"),
                "Harbor",
                season,
                s.as_str(),
            ),
            (
                format!("Harbor S{season:02}E{ep:02}E{:02}.mkv", ep + 1),
                "Harbor",
                season,
                double.as_str(),
            ),
            (
                format!("Harbor {season}x{ep:02} [720p].mkv"),
                "Harbor",
                season,
                s.as_str(),
            ),
            (
                format!("Harbor - {ep:03}.5 [BD].mkv"),
                "Harbor",
                1,
                frac.as_str(),
            ),
            (
                format!("[Sub] 港 第{season}期 第{ep:02}話 [WEB-DL].mp4"),
                "港",
                season,
                s.as_str(),
            ),
            (format!("港 [第{i:03}集] [AAC].mkv"), "港", 1, a.as_str()),
            (
                format!("Harbor [{i:03}v3] [2160p].mkv"),
                "Harbor",
                1,
                a.as_str(),
            ),
            (
                format!("[Grp] Harbor {i:03} [10bit][1920x1080].mkv"),
                "Harbor",
                1,
                a.as_str(),
            ),
        ];
        for (name, title, season, number) in episodes {
            let tags = from_path(Path::new(&name));
            assert_eq!(
                (tags.series.as_deref(), tags.season, tags.episode.as_deref()),
                (Some(title), Some(season), Some(number)),
                "{name}"
            );
            total += 1;
        }
    }
    assert_eq!(total, 1000);
    for name in [
        "[Sub] Harbor - 1080.mkv",
        "Harbor [2021].mkv",
        "[Grp] Harbor 2160 (BD).mkv",
        "Harbor Movie 02 [BD].mkv",
        "[Grp] Harbor Part 03.mkv",
        "Harbor (1920x1080).mkv",
        "Films/Station - 02.mkv",
        "Harbor (2004) [1920x1080][A0F01100].mkv",
    ] {
        assert!(from_path(Path::new(name)).episode.is_none(), "{name}");
    }
}

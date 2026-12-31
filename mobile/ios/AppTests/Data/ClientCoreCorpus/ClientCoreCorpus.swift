// Generated from crates/ferrex-client-core/fixtures by its wire_contract test (see README.md beside this file); do not edit.

import Foundation

/// ferrex-client-core's fixture corpus, as the server's own types render it
/// (`wire_contract`). Each answer carries the status and `Retry-After` its
/// fixture root decodes it with. The bytes are the fixture files' exactly:
/// each literal plus the file's final newline, whose SHA-256 `sha256` records.
enum ClientCoreCorpus {
    struct Answer: Sendable {
        let path: String
        let status: Int
        let retryAfter: String?
        let sha256: String
        let text: String

        /// The fixture file's bytes.
        var body: Data { Data((text + "\n").utf8) }
    }

    /// `playback/original.json`: A film the device plays as it is, with subtitles in and beside it. (4302 bytes)
    static let playbackOriginal = Answer(path: "playback/original.json", status: 200, retryAfter: nil,
        sha256: "231bc044c25c1cff85d7e8f584e14356190471490efed297bfd129e32fc4a44a", text: #"""
        {
          "data": {
            "audio": [
              {
                "about": "Dolby TrueHD 7.1 Atmos",
                "channels": 8,
                "codec": "truehd",
                "name": "",
                "original": true,
                "track": 1
              }
            ],
            "details": [
              {
                "label": "Original",
                "value": "4K HDR10 \#u{b7} HEVC \#u{b7} 62 Mb/s \#u{b7} MKV"
              },
              {
                "label": "Player",
                "value": "Media3"
              }
            ],
            "method": "original",
            "original": "4K HDR",
            "player": "media3",
            "qualities": [
              "original",
              "1080p",
              "720p",
              "480p"
            ],
            "session": "00000000-0000-4000-8000-000000000511",
            "source": {
              "audio": [
                {
                  "atmos": true,
                  "bit_rate": 4200000,
                  "channels": 8,
                  "codec": "truehd",
                  "default": true,
                  "index": 1,
                  "language": "eng",
                  "layout": "7.1",
                  "profile": "Dolby TrueHD + Dolby Atmos",
                  "sample_rate": 48000,
                  "title": "Surround"
                },
                {
                  "bit_rate": 640000,
                  "channels": 6,
                  "codec": "ac3",
                  "index": 2,
                  "language": "ger",
                  "layout": "5.1(side)",
                  "sample_rate": 48000,
                  "visual_impaired": true
                },
                {
                  "bit_rate": 192000,
                  "channels": 2,
                  "codec": "aac",
                  "index": 5,
                  "language": "eng",
                  "layout": "stereo",
                  "matches_default": true,
                  "sample_rate": 48000
                }
              ],
              "bit_rate": 62000000,
              "container": "matroska",
              "duration": 7265.5,
              "fonts": 2,
              "start": 0.0,
              "subtitles": [
                {
                  "codec": "hdmv_pgs_subtitle",
                  "form": "image",
                  "index": 3,
                  "indexed": true,
                  "language": "eng"
                },
                {
                  "codec": "dvd_subtitle",
                  "form": "image",
                  "index": 4,
                  "language": "ger"
                }
              ],
              "video": [
                {
                  "bit_depth": 10,
                  "bit_rate": 58000000,
                  "chroma": "4:2:0",
                  "codec": "hevc",
                  "codec_string": "hvc1.2.4.L153.B0",
                  "color": {
                    "chroma_location": "topleft",
                    "matrix": "bt2020nc",
                    "primaries": "bt2020",
                    "range": "tv",
                    "transfer": "smpte2084"
                  },
                  "default": true,
                  "dolby_vision": {
                    "compatibility": 6,
                    "enhancement_layer": true,
                    "level": 6,
                    "profile": 7
                  },
                  "frame_rate": [
                    24000,
                    1001
                  ],
                  "hdr10_plus": true,
                  "height": 2160,
                  "index": 0,
                  "interlaced": false,
                  "level": 153,
                  "light_level": {
                    "max_content": 1000,
                    "max_frame_average": 400
                  },
                  "mastering": {
                    "blue": [
                      0.131,
                      0.046
                    ],
                    "green": [
                      0.17,
                      0.797
                    ],
                    "max_luminance": 1000.0,
                    "min_luminance": 0.0001,
                    "red": [
                      0.708,
                      0.292
                    ],
                    "white": [
                      0.3127,
                      0.329
                    ]
                  },
                  "pixel_aspect": [
                    1,
                    1
                  ],
                  "pixel_format": "yuv420p10le",
                  "profile": "Main 10",
                  "rotation": 0,
                  "transfer": "pq",
                  "width": 3840
                }
              ]
            },
            "subtitles": [
              {
                "choice": {
                  "track": 3
                },
                "default": true,
                "delivery": {
                  "from": "player"
                },
                "hearing_impaired": true,
                "language": "eng",
                "title": "Captions"
              },
              {
                "choice": {
                  "track": 4
                },
                "commentary": true,
                "delivery": {
                  "from": "server"
                },
                "language": "ger"
              },
              {
                "choice": {
                  "file": "harbour.de.forced.srt"
                },
                "delivery": {
                  "address": "?subtitle=harbour.de.forced.srt&format=srt",
                  "format": "srt",
                  "from": "file"
                },
                "forced": true,
                "language": "de"
              }
            ]
          },
          "status": "success"
        }
        """#)

    /// `playback/converted.json`: The same film converted, with subtitles drawn into the picture. (5058 bytes)
    static let playbackConverted = Answer(path: "playback/converted.json", status: 200, retryAfter: nil,
        sha256: "fd94ab34168a8e4215970e26d510549509b44f85f2376d07da8e49def46fc3e6", text: #"""
        {
          "data": {
            "audio": [
              {
                "about": "Dolby Digital Plus 5.1, from Dolby TrueHD 7.1 Atmos",
                "channels": 6,
                "codec": "eac3",
                "name": "English",
                "original": false,
                "track": 1
              }
            ],
            "details": [
              {
                "label": "Original",
                "value": "4K HDR10 \#u{b7} HEVC \#u{b7} 62 Mb/s \#u{b7} MKV"
              },
              {
                "label": "Picture",
                "value": "4K HDR \#u{b7} HEVC \#u{b7} 25 Mb/s"
              },
              {
                "label": "Subtitles",
                "value": "Drawn into the picture"
              },
              {
                "label": "Why",
                "value": "These subtitles have to be drawn into the picture"
              },
              {
                "label": "Player",
                "value": "Media3"
              }
            ],
            "method": "video_converted",
            "note": "Converted to 4K HDR",
            "original": "4K HDR",
            "player": "media3",
            "qualities": [
              "original",
              "1080p",
              "720p",
              "480p"
            ],
            "reasons": [
              {
                "detail": "VobSub",
                "kind": "subtitles"
              }
            ],
            "session": "00000000-0000-4000-8000-000000000512",
            "source": {
              "audio": [
                {
                  "atmos": true,
                  "bit_rate": 4200000,
                  "channels": 8,
                  "codec": "truehd",
                  "default": true,
                  "index": 1,
                  "language": "eng",
                  "layout": "7.1",
                  "profile": "Dolby TrueHD + Dolby Atmos",
                  "sample_rate": 48000,
                  "title": "Surround"
                },
                {
                  "bit_rate": 640000,
                  "channels": 6,
                  "codec": "ac3",
                  "index": 2,
                  "language": "ger",
                  "layout": "5.1(side)",
                  "sample_rate": 48000,
                  "visual_impaired": true
                },
                {
                  "bit_rate": 192000,
                  "channels": 2,
                  "codec": "aac",
                  "index": 5,
                  "language": "eng",
                  "layout": "stereo",
                  "matches_default": true,
                  "sample_rate": 48000
                }
              ],
              "bit_rate": 62000000,
              "container": "matroska",
              "duration": 7265.5,
              "fonts": 2,
              "start": 0.0,
              "subtitles": [
                {
                  "codec": "hdmv_pgs_subtitle",
                  "form": "image",
                  "index": 3,
                  "indexed": true,
                  "language": "eng"
                },
                {
                  "codec": "dvd_subtitle",
                  "form": "image",
                  "index": 4,
                  "language": "ger"
                }
              ],
              "video": [
                {
                  "bit_depth": 10,
                  "bit_rate": 58000000,
                  "chroma": "4:2:0",
                  "codec": "hevc",
                  "codec_string": "hvc1.2.4.L153.B0",
                  "color": {
                    "chroma_location": "topleft",
                    "matrix": "bt2020nc",
                    "primaries": "bt2020",
                    "range": "tv",
                    "transfer": "smpte2084"
                  },
                  "default": true,
                  "dolby_vision": {
                    "compatibility": 6,
                    "enhancement_layer": true,
                    "level": 6,
                    "profile": 7
                  },
                  "frame_rate": [
                    24000,
                    1001
                  ],
                  "hdr10_plus": true,
                  "height": 2160,
                  "index": 0,
                  "interlaced": false,
                  "level": 153,
                  "light_level": {
                    "max_content": 1000,
                    "max_frame_average": 400
                  },
                  "mastering": {
                    "blue": [
                      0.131,
                      0.046
                    ],
                    "green": [
                      0.17,
                      0.797
                    ],
                    "max_luminance": 1000.0,
                    "min_luminance": 0.0001,
                    "red": [
                      0.708,
                      0.292
                    ],
                    "white": [
                      0.3127,
                      0.329
                    ]
                  },
                  "pixel_aspect": [
                    1,
                    1
                  ],
                  "pixel_format": "yuv420p10le",
                  "profile": "Main 10",
                  "rotation": 0,
                  "transfer": "pq",
                  "width": 3840
                }
              ]
            },
            "stream": "?transcode_session=00000000-0000-4000-8000-000000000512&asset=main.m3u8",
            "subtitle": {
              "track": 4
            },
            "subtitles": [
              {
                "choice": {
                  "track": 3
                },
                "default": true,
                "delivery": {
                  "from": "server"
                },
                "hearing_impaired": true,
                "language": "eng",
                "title": "Captions"
              },
              {
                "choice": {
                  "track": 4
                },
                "commentary": true,
                "delivery": {
                  "from": "server"
                },
                "language": "ger"
              },
              {
                "choice": {
                  "file": "harbour.de.forced.srt"
                },
                "delivery": {
                  "from": "player",
                  "name": "German (forced)"
                },
                "forced": true,
                "language": "de"
              }
            ],
            "video": {
              "bit_rate": 25000000,
              "codec": "hevc",
              "frame_rate": [
                24000,
                1001
              ],
              "hdr": true,
              "height": 2160,
              "original": false,
              "width": 3840
            }
          },
          "status": "success"
        }
        """#)

    /// `playback/elsewhere.json`: Another cut of it from a friend's server, while the file here is away. (4797 bytes)
    static let playbackElsewhere = Answer(path: "playback/elsewhere.json", status: 200, retryAfter: nil,
        sha256: "671cd8368e8c9c6c8deeb21fc3d9f0f0946213125a984f46922bee50652202d5", text: #"""
        {
          "data": {
            "audio": [
              {
                "about": "Dolby TrueHD 7.1 Atmos",
                "channels": 8,
                "codec": "truehd",
                "name": "",
                "original": true,
                "track": 1
              }
            ],
            "details": [
              {
                "label": "Original",
                "value": "4K HDR10 \#u{b7} HEVC \#u{b7} 62 Mb/s \#u{b7} MKV"
              },
              {
                "label": "Player",
                "value": "Media3"
              }
            ],
            "method": "original",
            "note": "Plays from Aunt Olive",
            "original": "4K HDR",
            "player": "media3",
            "qualities": [
              "original",
              "1080p",
              "720p",
              "480p"
            ],
            "session": "00000000-0000-4000-8000-000000000513",
            "source": {
              "audio": [
                {
                  "atmos": true,
                  "bit_rate": 4200000,
                  "channels": 8,
                  "codec": "truehd",
                  "default": true,
                  "index": 1,
                  "language": "eng",
                  "layout": "7.1",
                  "profile": "Dolby TrueHD + Dolby Atmos",
                  "sample_rate": 48000,
                  "title": "Surround"
                },
                {
                  "bit_rate": 640000,
                  "channels": 6,
                  "codec": "ac3",
                  "index": 2,
                  "language": "ger",
                  "layout": "5.1(side)",
                  "sample_rate": 48000,
                  "visual_impaired": true
                },
                {
                  "bit_rate": 192000,
                  "channels": 2,
                  "codec": "aac",
                  "index": 5,
                  "language": "eng",
                  "layout": "stereo",
                  "matches_default": true,
                  "sample_rate": 48000
                }
              ],
              "bit_rate": 62000000,
              "container": "matroska",
              "duration": 7265.5,
              "fonts": 2,
              "start": 0.0,
              "subtitles": [
                {
                  "codec": "hdmv_pgs_subtitle",
                  "form": "image",
                  "index": 3,
                  "indexed": true,
                  "language": "eng"
                },
                {
                  "codec": "dvd_subtitle",
                  "form": "image",
                  "index": 4,
                  "language": "ger"
                }
              ],
              "video": [
                {
                  "bit_depth": 10,
                  "bit_rate": 58000000,
                  "chroma": "4:2:0",
                  "codec": "hevc",
                  "codec_string": "hvc1.2.4.L153.B0",
                  "color": {
                    "chroma_location": "topleft",
                    "matrix": "bt2020nc",
                    "primaries": "bt2020",
                    "range": "tv",
                    "transfer": "smpte2084"
                  },
                  "default": true,
                  "dolby_vision": {
                    "compatibility": 6,
                    "enhancement_layer": true,
                    "level": 6,
                    "profile": 7
                  },
                  "frame_rate": [
                    24000,
                    1001
                  ],
                  "hdr10_plus": true,
                  "height": 2160,
                  "index": 0,
                  "interlaced": false,
                  "level": 153,
                  "light_level": {
                    "max_content": 1000,
                    "max_frame_average": 400
                  },
                  "mastering": {
                    "blue": [
                      0.131,
                      0.046
                    ],
                    "green": [
                      0.17,
                      0.797
                    ],
                    "max_luminance": 1000.0,
                    "min_luminance": 0.0001,
                    "red": [
                      0.708,
                      0.292
                    ],
                    "white": [
                      0.3127,
                      0.329
                    ]
                  },
                  "pixel_aspect": [
                    1,
                    1
                  ],
                  "pixel_format": "yuv420p10le",
                  "profile": "Main 10",
                  "rotation": 0,
                  "transfer": "pq",
                  "width": 3840
                }
              ]
            },
            "sources": [
              {
                "about": "4K HDR \#u{b7} HEVC",
                "cut": "1 h 57 min",
                "file": "00000000-0000-4000-8000-000000000501",
                "name": "This server",
                "trouble": "Does not answer"
              },
              {
                "about": "4K HDR \#u{b7} HEVC",
                "cut": "Director's cut, 2 h 11 min",
                "file": "00000000-0000-4000-8000-000000000502",
                "name": "Aunt Olive",
                "plays": true
              }
            ],
            "starts_at": 1800.5,
            "subtitles": [
              {
                "choice": {
                  "track": 3
                },
                "default": true,
                "delivery": {
                  "from": "player"
                },
                "hearing_impaired": true,
                "language": "eng",
                "title": "Captions"
              },
              {
                "choice": {
                  "track": 4
                },
                "commentary": true,
                "delivery": {
                  "from": "server"
                },
                "language": "ger"
              },
              {
                "choice": {
                  "file": "harbour.de.forced.srt"
                },
                "delivery": {
                  "address": "?subtitle=harbour.de.forced.srt&format=srt",
                  "format": "srt",
                  "from": "file"
                },
                "forced": true,
                "language": "de"
              }
            ]
          },
          "status": "success"
        }
        """#)

    /// `catalog_directory/permitted.json`: Two permitted libraries including private clips. (1142 bytes)
    static let catalogDirectory = Answer(path: "catalog_directory/permitted.json", status: 200, retryAfter: nil,
        sha256: "25c9cccff2711a860c4d244c3f30e8da45f97a5cfc09a303d23605e651a7b4ec", text: #"""
        {
          "data": {
            "scope": {
              "account_id": "00000000-0000-4000-8000-000000000acc",
              "corpus_revision": 11,
              "policy_revision": 7,
              "server_id": "00000000-0000-4000-8000-00000000005e"
            },
            "value": {
              "access": {
                "account_id": "00000000-0000-4000-8000-000000000acc",
                "corpus_revision": 11,
                "expires_at": "2023-11-15T22:13:20Z",
                "permitted_library_ids": [
                  "00000000-0000-4000-8000-0000000000a1",
                  "00000000-0000-4000-8000-0000000000a2"
                ],
                "policy_revision": 7,
                "server_id": "00000000-0000-4000-8000-00000000005e",
                "verified_at": "2023-11-14T22:13:20Z"
              },
              "libraries": [
                {
                  "enabled": true,
                  "family": "music",
                  "id": "00000000-0000-4000-8000-0000000000a1",
                  "name": "Records",
                  "private": false
                },
                {
                  "enabled": true,
                  "family": "personal_videos",
                  "id": "00000000-0000-4000-8000-0000000000a2",
                  "name": "Clips",
                  "private": true
                }
              ]
            },
            "version": "1"
          },
          "status": "success"
        }
        """#)

    /// `catalog_page/music.json`: One recording with cover artwork and a continuation. (883 bytes)
    static let catalogMusic = Answer(path: "catalog_page/music.json", status: 200, retryAfter: nil,
        sha256: "2fdeb73e2aae53ffaf1461fbe5165b10452b796e6f7f2fca991fbb1ccc2b4d6d", text: #"""
        {
          "data": {
            "scope": {
              "account_id": "00000000-0000-4000-8000-000000000acc",
              "corpus_revision": 11,
              "policy_revision": 7,
              "server_id": "00000000-0000-4000-8000-00000000005e"
            },
            "value": {
              "entries": [
                {
                  "available": true,
                  "cover_revision": 2,
                  "kind": "music.recording",
                  "revision": 3,
                  "target": {
                    "item": "00000000-0000-4000-8000-000000000033",
                    "library": "00000000-0000-4000-8000-0000000000a1"
                  },
                  "title": "First light"
                }
              ],
              "library": "00000000-0000-4000-8000-0000000000a1",
              "next": {
                "after": "00000000-0000-4000-8000-000000000033",
                "library": "00000000-0000-4000-8000-0000000000a1",
                "revision": 19
              },
              "revision": 19
            },
            "version": "1"
          },
          "status": "success"
        }
        """#)

    /// `catalog_open/audio.json`: An audio-only rendition with a saved time. (1656 bytes)
    static let catalogAudio = Answer(path: "catalog_open/audio.json", status: 200, retryAfter: nil,
        sha256: "6500b448ab66729868dd4c8baff0a7627190fe345314ccc8d33334af1825a1e0", text: #"""
        {
          "data": {
            "scope": {
              "account_id": "00000000-0000-4000-8000-000000000acc",
              "corpus_revision": 11,
              "policy_revision": 7,
              "server_id": "00000000-0000-4000-8000-00000000005e"
            },
            "value": {
              "delivery": "catalog_resource",
              "lease": {
                "expires_at": "2023-11-15T02:13:20Z",
                "id": "00000000-0000-4000-8000-000000000038"
              },
              "manifest": {
                "content": "audio",
                "edition": "00000000-0000-4000-8000-000000000034",
                "kind": "music.recording",
                "parts": [
                  {
                    "asset": "00000000-0000-4000-8000-000000000037",
                    "asset_revision": 8,
                    "duration_ms": 180000,
                    "extent": {
                      "kind": "whole"
                    },
                    "id": "00000000-0000-4000-8000-000000000036"
                  }
                ],
                "rendition": "00000000-0000-4000-8000-000000000035",
                "revision": 7,
                "target": {
                  "item": "00000000-0000-4000-8000-000000000033",
                  "library": "00000000-0000-4000-8000-0000000000a1"
                }
              },
              "position": {
                "bookmark": {
                  "edition": "00000000-0000-4000-8000-000000000034",
                  "location": {
                    "kind": "time",
                    "offset_ms": 1234,
                    "part": "00000000-0000-4000-8000-000000000036"
                  },
                  "manifest_revision": 7,
                  "target": {
                    "item": "00000000-0000-4000-8000-000000000033",
                    "library": "00000000-0000-4000-8000-0000000000a1"
                  }
                },
                "revision": 5
              },
              "presentation": "audio"
            },
            "version": "1"
          },
          "status": "success"
        }
        """#)

    /// `admin_scans/manual.json`: A persisted manual run visible to a library operator. (631 bytes)
    static let adminScans = Answer(path: "admin_scans/manual.json", status: 200, retryAfter: nil,
        sha256: "10ff1f0138790df15b866450903f8d75a3a5bc1a6111c72ce8ed2e891d46a445", text: #"""
        {
          "data": {
            "runs": [
              {
                "completed_items": 8,
                "correlation_id": "00000000-0000-4000-8000-000000000062",
                "dead_lettered_items": 0,
                "last_error": null,
                "library_id": "00000000-0000-4000-8000-0000000000a1",
                "mode": "manual",
                "retrying_items": 1,
                "scan_id": "00000000-0000-4000-8000-000000000061",
                "sequence": 10,
                "started_at": "2023-11-14T22:13:20Z",
                "status": "running",
                "terminal_at": null,
                "total_items": 20,
                "updated_at": "2023-11-14T22:13:20Z"
              }
            ],
            "version": 1
          },
          "status": "success"
        }
        """#)

    /// `admin_libraries/movies.json`: Library configuration without media. (561 bytes)
    static let adminLibraries = Answer(path: "admin_libraries/movies.json", status: 200, retryAfter: nil,
        sha256: "d8e3afde0ace231607e084a53344f1515cefb005b8e2ec99a1bc2488d2e0fa63", text: #"""
        {
          "data": [
            {
              "analyze_on_scan": false,
              "auto_scan": false,
              "created_at": "2025-11-14T12:00:00Z",
              "enabled": true,
              "id": "00000000-0000-4000-8000-0000000000a1",
              "last_scan": null,
              "library_type": "Movies",
              "max_retry_attempts": 3,
              "media": null,
              "movie_ref_batch_size": 250,
              "name": "Cinema",
              "paths": [
                "/media/cinema"
              ],
              "scan_interval_minutes": 90,
              "updated_at": "2025-11-14T12:00:00Z",
              "watch_for_changes": true
            }
          ],
          "status": "success"
        }
        """#)

    /// `admin_security/complete.json`: All four administrator settings groups. (895 bytes)
    static let adminSecurity = Answer(path: "admin_security/complete.json", status: 200, retryAfter: nil,
        sha256: "ef6feb4675669e383ed671faeab0f31de0ac7b31d48ebe8624a27154a4d79e8b", text: #"""
        {
          "data": {
            "admin_password_policy": {
              "enforce": true,
              "min_length": 12,
              "require_lowercase": true,
              "require_number": true,
              "require_special": false,
              "require_uppercase": true
            },
            "device_trust_policy": {
              "admin_pin_unlock_enabled": false,
              "pin_lockout_minutes": 15,
              "pin_max_attempts": 5,
              "remember_device_default": false,
              "trust_duration_days": 14
            },
            "pin_policy": {
              "max_consecutive_identical": 2,
              "max_length": 8,
              "min_length": 4,
              "reject_repeated_digits": true,
              "reject_sequential_digits": true,
              "require_numeric": true
            },
            "user_password_policy": {
              "enforce": true,
              "min_length": 12,
              "require_lowercase": true,
              "require_number": true,
              "require_special": false,
              "require_uppercase": true
            }
          },
          "status": "success"
        }
        """#)

    /// `admin_users/directory.json`: A complete directory including an inactive account. (883 bytes)
    static let adminUsers = Answer(path: "admin_users/directory.json", status: 200, retryAfter: nil,
        sha256: "91c0541cdac39dce4467bd6c447cc9b445c633492e9939557dc94728681a74fc", text: #"""
        {
          "data": {
            "limit": 256,
            "offset": 0,
            "total": 2,
            "users": [
              {
                "avatar_url": null,
                "created_at": 1700000000,
                "display_name": "Guest",
                "email": null,
                "id": "00000000-0000-4000-8000-000000000001",
                "is_active": true,
                "last_login": null,
                "roles": [
                  "user"
                ],
                "session_count": 0,
                "updated_at": 1700000010,
                "username": "sample-1"
              },
              {
                "avatar_url": null,
                "created_at": 1700000000,
                "display_name": "Guest",
                "email": null,
                "id": "00000000-0000-4000-8000-000000000002",
                "is_active": false,
                "last_login": null,
                "roles": [
                  "user"
                ],
                "session_count": 0,
                "updated_at": 1700000010,
                "username": "sample-2"
              }
            ]
          },
          "status": "success"
        }
        """#)

    /// `admin_roles/default.json`: Flattened role and permission names. (313 bytes)
    static let adminRoles = Answer(path: "admin_roles/default.json", status: 200, retryAfter: nil,
        sha256: "d7d72d8d0623c3bf4f1b059e74b2dd9c51f315e712bc2c8fc95ecbe4f62a211f", text: #"""
        {
          "data": {
            "roles": [
              {
                "created_at": 1700000000,
                "description": "Default",
                "id": "00000000-0000-4000-8000-0000000000e2",
                "is_system": true,
                "name": "user",
                "permissions": [
                  "media:stream"
                ]
              }
            ]
          },
          "status": "success"
        }
        """#)

    /// `admin_policy/restricted.json`: Only one library is visible to the target. (320 bytes)
    static let adminPolicy = Answer(path: "admin_policy/restricted.json", status: 200, retryAfter: nil,
        sha256: "d220cd4ea4c44c746bf4ca5a9f2220111db6d7dea269ba6c90511a857b2c1215", text: #"""
        {
          "data": {
            "account_id": "00000000-0000-4000-8000-000000000001",
            "all_libraries": false,
            "library_ids": [
              "00000000-0000-4000-8000-0000000000a1"
            ],
            "revision": 6,
            "updated_at": "2025-11-14T12:00:00Z",
            "updated_by": "00000000-0000-4000-8000-000000000acc"
          },
          "status": "success"
        }
        """#)

    /// `account_devices/same_label.json`: Two device registrations with the same label. (1845 bytes)
    static let accountDevices = Answer(path: "account_devices/same_label.json", status: 200, retryAfter: nil,
        sha256: "18f5e986da5b1eee622701d1f53d94f3466b0a732b3d3945b29f42adb5ee95ca", text: #"""
        {
          "data": [
            {
              "app_version": null,
              "auto_login_enabled": false,
              "created_at": "2023-11-14T22:13:20Z",
              "failed_attempts": 0,
              "fingerprint": "example",
              "first_authenticated_at": "2023-11-14T22:13:20Z",
              "first_authenticated_by": "00000000-0000-4000-8000-000000000acc",
              "hardware_id": null,
              "id": "00000000-0000-4000-8000-0000000000d3",
              "last_activity": "2023-11-14T22:13:20Z",
              "last_seen_at": "2023-11-14T22:13:20Z",
              "locked_until": null,
              "metadata": {
                "internal": "not-for-projection"
              },
              "name": "Living room",
              "pin_configured": false,
              "platform": "android",
              "revoked_at": null,
              "revoked_by": null,
              "revoked_reason": null,
              "status": "trusted",
              "trusted_until": null,
              "updated_at": "2023-11-14T22:13:20Z",
              "user_id": "00000000-0000-4000-8000-000000000acc"
            },
            {
              "app_version": null,
              "auto_login_enabled": false,
              "created_at": "2023-11-14T22:13:20Z",
              "failed_attempts": 0,
              "fingerprint": "example",
              "first_authenticated_at": "2023-11-14T22:13:20Z",
              "first_authenticated_by": "00000000-0000-4000-8000-000000000acc",
              "hardware_id": null,
              "id": "00000000-0000-4000-8000-0000000000d2",
              "last_activity": "2023-11-14T22:13:20Z",
              "last_seen_at": "2023-11-14T22:13:20Z",
              "locked_until": null,
              "metadata": {
                "internal": "not-for-projection"
              },
              "name": "Living room",
              "pin_configured": true,
              "platform": "ios",
              "revoked_at": null,
              "revoked_by": null,
              "revoked_reason": null,
              "status": "trusted",
              "trusted_until": null,
              "updated_at": "2023-11-14T22:13:20Z",
              "user_id": "00000000-0000-4000-8000-000000000acc"
            }
          ],
          "status": "success"
        }
        """#)

    /// `account_permissions/operator.json`: A non-admin role with an explicit false override. (453 bytes)
    static let accountPermissions = Answer(path: "account_permissions/operator.json", status: 200, retryAfter: nil,
        sha256: "c00aa06e2545cfa4644c89585355f8ae207039ff392994114c0f5e1f6c301e03", text: #"""
        {
          "data": {
            "permissions": {
              "libraries:read": true,
              "users:delete": false,
              "users:manage_roles": true,
              "users:read": true
            },
            "roles": [
              {
                "created_at": 1700000000,
                "description": null,
                "id": "00000000-0000-4000-8000-0000000000e1",
                "is_system": false,
                "name": "operator"
              }
            ],
            "user_id": "00000000-0000-4000-8000-000000000acc"
          },
          "status": "success"
        }
        """#)

    /// `account_preferences/on.json`: The server preference visible to a playback login. (102 bytes)
    static let accountPreferences = Answer(path: "account_preferences/on.json", status: 200, retryAfter: nil,
        sha256: "19ec6dfe994208d0addce6ac1f6598eacaa89c615608b803058051cf12ac871e", text: #"""
        {
          "data": {
            "auto_login_enabled": false,
            "subtitle_mode": "on"
          },
          "status": "success"
        }
        """#)

    /// `channel_preview/manual.json`: A finite channel preview. (1106 bytes)
    static let channelPreview = Answer(path: "channel_preview/manual.json", status: 200, retryAfter: nil,
        sha256: "95d3931fb3361b3d7b6e4645e732a382a24371de3a4bca06df175c276aa33c10", text: #"""
        {
          "data": {
            "authoring_provenance": null,
            "content_hash": "v1:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "entries": [
              {
                "duration_ms": 700000,
                "locked": false,
                "media_id": {
                  "Movie": "00000000-0000-4000-8000-000000000110"
                },
                "occurrence_id": "00000000-0000-4000-8000-000000000acf",
                "resume_position_ms": 91500,
                "source_media_id": {
                  "Movie": "00000000-0000-4000-8000-000000000110"
                },
                "title": "Harbour"
              }
            ],
            "expires_at": 1700000000,
            "preview_id": "00000000-0000-4000-8000-000000000ca0",
            "request": {
              "additional_library_ids": [],
              "library_id": "00000000-0000-4000-8000-0000000000a1",
              "policy": {
                "max_entries": 50,
                "repeat": "stop"
              },
              "source": {
                "kind": "manual",
                "media_ids": [
                  {
                    "Movie": "00000000-0000-4000-8000-000000000110"
                  }
                ]
              },
              "title": "Coast"
            },
            "schema_version": 1,
            "warnings": []
          },
          "status": "success"
        }
        """#)

    /// `series_reference/follow.json`: A verified local Follow target. (3085 bytes)
    static let seriesReference = Answer(path: "series_reference/follow.json", status: 200, retryAfter: nil,
        sha256: "822c278a51eaa4b73de76ace7ff7d6485ae5b4aeda0d7d95ea6c92dbbb8cdd77", text: #"""
        {
          "data": {
            "authority": {
              "account_id": "00000000-0000-4000-8000-000000000acc",
              "corpus_revision": 11,
              "policy_revision": 7,
              "server_id": "00000000-0000-4000-8000-00000000005e"
            },
            "items": [
              {
                "library_id": "00000000-0000-4000-8000-0000000000a2",
                "media_id": {
                  "Series": "00000000-0000-4000-8000-000000000201"
                },
                "reference": {
                  "Series": {
                    "created_at": "2023-11-14T22:13:20Z",
                    "details": {
                      "alternative_titles": [],
                      "available_episodes": null,
                      "available_seasons": null,
                      "backdrop_path": null,
                      "cast": [],
                      "content_rating": null,
                      "content_ratings": [],
                      "crew": [],
                      "episode_groups": [],
                      "episode_run_time": [],
                      "external_ids": {
                        "facebook_id": null,
                        "freebase_id": null,
                        "freebase_mid": null,
                        "imdb_id": null,
                        "instagram_id": null,
                        "tiktok_id": null,
                        "tvdb_id": null,
                        "twitter_id": null,
                        "wikidata_id": null,
                        "youtube_id": null
                      },
                      "first_air_date": "2021-12-01",
                      "genres": [],
                      "homepage": null,
                      "id": 400,
                      "images": {
                        "backdrops": [],
                        "logos": [],
                        "posters": [],
                        "stills": []
                      },
                      "in_production": null,
                      "keywords": [],
                      "last_air_date": null,
                      "logo_path": null,
                      "metadata_coverage": [],
                      "name": "Winter",
                      "networks": [],
                      "number_of_episodes": null,
                      "number_of_seasons": null,
                      "origin_countries": [],
                      "original_language": null,
                      "original_name": null,
                      "overview": null,
                      "popularity": null,
                      "poster_path": null,
                      "primary_backdrop_iid": null,
                      "primary_poster_iid": "00000000-0000-4000-8000-0000000000c1",
                      "production_companies": [],
                      "production_countries": [],
                      "recommendations": [],
                      "release_dates": [],
                      "similar": [],
                      "spoken_languages": [],
                      "status": null,
                      "tagline": null,
                      "translations": [],
                      "videos": [],
                      "vote_average": null,
                      "vote_count": null
                    },
                    "discovered_at": "2023-11-14T22:13:20Z",
                    "endpoint": "/series/1",
                    "id": "00000000-0000-4000-8000-000000000201",
                    "library_id": "00000000-0000-4000-8000-0000000000a2",
                    "title": "Winter",
                    "tmdb_id": 400
                  }
                }
              }
            ],
            "request_id": "00000000-0000-4000-8000-00000000beef",
            "schema_version": 1
          },
          "status": "success"
        }
        """#)

    /// `channel_capabilities/negotiated.json`: Advertised personal, finite and collection programming. (1566 bytes)
    static let channelCapabilities = Answer(path: "channel_capabilities/negotiated.json", status: 200, retryAfter: nil,
        sha256: "af68614c0e52ff039fefe6c496d2038e9085d64ef34ce37d95d6c7038ec09b6c", text: #"""
        {
          "data": {
            "clock_policy": "selected_channel_only_v1",
            "collection_source": {
              "adoption": "inactive_start_ack_v1",
              "complete_source": true,
              "max_expanded_members": 100000,
              "max_libraries": 50,
              "max_logical_members": 10000,
              "resolution_timeout_seconds": 5,
              "version": 1
            },
            "item_navigation_version": 1,
            "max_entries": 50,
            "multiple_active_devices": false,
            "personal_channels": {
              "bulk_watch_commands": true,
              "caught_up": [
                "wait",
                "repeat"
              ],
              "collection_processing": [
                "after_episode",
                "after_turn",
                "after_series"
              ],
              "definition_schema_version": 2,
              "follow": true,
              "identified_ordinary_viewings": true,
              "independent_start": [
                "from_ordinary",
                "beginning"
              ],
              "manual_watch_commands": true,
              "max_forecast_items": 50,
              "max_sources": 50,
              "max_turn_items": 50,
              "progress_policies": [
                "ordinary",
                "independent"
              ],
              "refresh_after_ms": 30000,
              "session_schema_version": 2,
              "source_orders": [
                "ordered",
                "shuffled_rounds"
              ],
              "turn_lengths": [
                "one_item",
                "episode_count",
                "approximate_time"
              ],
              "undo": true,
              "version": 1
            },
            "proposal_authoring": true,
            "receipt_only_version": 1,
            "repeat": [
              "stop"
            ],
            "retained_resume_version": 1,
            "schema_version": 1,
            "takeover_supported": true
          },
          "status": "success"
        }
        """#)

    /// `channel_capabilities/legacy.json`: A finite-only server. (278 bytes)
    static let channelLegacy = Answer(path: "channel_capabilities/legacy.json", status: 200, retryAfter: nil,
        sha256: "4bc6c6915c207f4c2a30bbe0abe87cf3ffa4b5a39928c3eac88e610ba6a3e040", text: #"""
        {
          "data": {
            "clock_policy": "selected_channel_only_v1",
            "max_entries": 50,
            "multiple_active_devices": false,
            "proposal_authoring": false,
            "repeat": [
              "stop"
            ],
            "schema_version": 1,
            "takeover_supported": false
          },
          "status": "success"
        }
        """#)

    /// `channel_directory/both.json`: A private finite and a managed Following channel. (2406 bytes)
    static let channelDirectory = Answer(path: "channel_directory/both.json", status: 200, retryAfter: nil,
        sha256: "f05eee7cae031746570b52d8592e6cabf1d783a949cd9d81e9d57beffcc83a73", text: #"""
        {
          "data": [
            {
              "definition": {
                "archived": false,
                "id": "00000000-0000-4000-8000-000000000ca1",
                "preview": {
                  "authoring_provenance": null,
                  "content_hash": "v1:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                  "entries": [
                    {
                      "duration_ms": 700000,
                      "locked": false,
                      "media_id": {
                        "Movie": "00000000-0000-4000-8000-000000000110"
                      },
                      "occurrence_id": "00000000-0000-4000-8000-000000000acf",
                      "resume_position_ms": 91500,
                      "source_media_id": {
                        "Movie": "00000000-0000-4000-8000-000000000110"
                      },
                      "title": "Harbour"
                    }
                  ],
                  "expires_at": 1700000000,
                  "preview_id": "00000000-0000-4000-8000-000000000ca0",
                  "request": {
                    "additional_library_ids": [],
                    "library_id": "00000000-0000-4000-8000-0000000000a1",
                    "policy": {
                      "max_entries": 50,
                      "repeat": "stop"
                    },
                    "source": {
                      "kind": "manual",
                      "media_ids": [
                        {
                          "Movie": "00000000-0000-4000-8000-000000000110"
                        }
                      ]
                    },
                    "title": "Coast"
                  },
                  "schema_version": 1,
                  "warnings": []
                },
                "revision": 4,
                "schema_version": 1
              },
              "kind": "finite"
            },
            {
              "definition": {
                "archived": false,
                "follow_role": "normal_personal",
                "id": "00000000-0000-4000-8000-000000000ca2",
                "revision": 6,
                "schema_version": 2,
                "source_order": "ordered",
                "sources": [
                  {
                    "caught_up": "wait",
                    "collection_processing": "after_episode",
                    "independent_start": null,
                    "progress_policy": "ordinary",
                    "source": {
                      "kind": "series",
                      "media_id": {
                        "Series": "00000000-0000-4000-8000-000000000201"
                      }
                    },
                    "source_id": "00000000-0000-4000-8000-000000000c01"
                  }
                ],
                "title": "Following",
                "turn_length": {
                  "kind": "one_item"
                }
              },
              "kind": "personal"
            }
          ],
          "status": "success"
        }
        """#)

    /// `channel_mode/active.json`: A session selected by this device. (1978 bytes)
    static let channelMode = Answer(path: "channel_mode/active.json", status: 200, retryAfter: nil,
        sha256: "d25bac0ede4a0e3038fb9877536a03ad87f54ff8ed53f62a5755a810ede24367", text: #"""
        {
          "data": {
            "mode": {
              "active_channel_id": "00000000-0000-4000-8000-000000000ca1",
              "device_id": "00000000-0000-4000-8000-0000000000d1",
              "generation": 9,
              "revision": 8
            },
            "sessions": [
              {
                "kind": "finite",
                "session": {
                  "channel_id": "00000000-0000-4000-8000-000000000ca1",
                  "cursor": 0,
                  "duration_ms": 700000,
                  "has_started": true,
                  "id": "00000000-0000-4000-8000-000000000c33",
                  "last_engine_generation": 1,
                  "last_event_sequence": 2,
                  "lineup": {
                    "content_hash": "v1:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "definition_revision": 4,
                    "entries": [
                      {
                        "duration_ms": 700000,
                        "locked": false,
                        "media_id": {
                          "Movie": "00000000-0000-4000-8000-000000000110"
                        },
                        "occurrence_id": "00000000-0000-4000-8000-000000000acf",
                        "resume_position_ms": 91500,
                        "source_media_id": {
                          "Movie": "00000000-0000-4000-8000-000000000110"
                        },
                        "title": "Harbour"
                      }
                    ],
                    "id": "00000000-0000-4000-8000-000000000c34"
                  },
                  "position_ms": 92300,
                  "revision": 2,
                  "status": "playing",
                  "ticket": {
                    "channel_id": "00000000-0000-4000-8000-000000000ca1",
                    "directive_id": "00000000-0000-4000-8000-000000000dd1",
                    "lease_epoch": null,
                    "media_id": {
                      "Movie": "00000000-0000-4000-8000-000000000110"
                    },
                    "occurrence_id": "00000000-0000-4000-8000-000000000acf",
                    "resume_position_ms": 91500,
                    "server_generation": 9,
                    "session_id": "00000000-0000-4000-8000-000000000c33"
                  }
                }
              }
            ]
          },
          "status": "success"
        }
        """#)

    /// `channel_forecast/personal.json`: A renewable forecast under this grant. (1025 bytes)
    static let channelForecast = Answer(path: "channel_forecast/personal.json", status: 200, retryAfter: nil,
        sha256: "c84de925357967e67380f13c50ea26c5e6a64d51e31330e7a3b3a46397fd75de", text: #"""
        {
          "data": {
            "corpus_revision": 11,
            "definition_revision": 6,
            "evaluated_at": 1700000000,
            "forecast_revision": "f1",
            "has_more": false,
            "notices": [],
            "policy_revision": 7,
            "refresh_after_ms": 30000,
            "scheduler_revision": 3,
            "stale": false,
            "turns": [
              {
                "items": [
                  {
                    "canonical_media_key": {
                      "episode_number": 1,
                      "kind": "episode",
                      "provider": "tmdb",
                      "season_number": 1,
                      "series_id": 400
                    },
                    "duration_ms": 1300000,
                    "media_id": {
                      "Episode": "00000000-0000-4000-8000-000000000401"
                    },
                    "resume_position_ms": 40000,
                    "title": "In Perpetuity"
                  }
                ],
                "partial": false,
                "preview_turn_key": "t1",
                "progress_policy": "ordinary",
                "source_id": "00000000-0000-4000-8000-000000000c01"
              }
            ],
            "watch_revision": 10
          },
          "status": "success"
        }
        """#)

    /// `movie_reference/detail.json`: A verified movie with its own file outside the sync cache. (3398 bytes)
    static let movieReference = Answer(path: "movie_reference/detail.json", status: 200, retryAfter: nil,
        sha256: "38d3f312d00d3a781593f8234ef448aa16da8727e4fdc56c6d29adb393b852b0", text: #"""
        {
          "data": {
            "authority": {
              "account_id": "00000000-0000-4000-8000-000000000acc",
              "corpus_revision": 11,
              "policy_revision": 7,
              "server_id": "00000000-0000-4000-8000-00000000005e"
            },
            "items": [
              {
                "library_id": "00000000-0000-4000-8000-0000000000a1",
                "media_id": {
                  "Movie": "00000000-0000-4000-8000-000000000110"
                },
                "reference": {
                  "Movie": {
                    "details": {
                      "alternative_titles": [],
                      "backdrop_path": null,
                      "budget": null,
                      "cast": [],
                      "collection": null,
                      "content_rating": null,
                      "content_ratings": [],
                      "crew": [],
                      "external_ids": {
                        "facebook_id": null,
                        "freebase_id": null,
                        "freebase_mid": null,
                        "imdb_id": null,
                        "instagram_id": null,
                        "tiktok_id": null,
                        "tvdb_id": null,
                        "twitter_id": null,
                        "wikidata_id": null,
                        "youtube_id": null
                      },
                      "genres": [
                        {
                          "id": 18,
                          "name": "Drama"
                        }
                      ],
                      "homepage": null,
                      "id": 700,
                      "images": {
                        "backdrops": [],
                        "logos": [],
                        "posters": [],
                        "stills": []
                      },
                      "keywords": [],
                      "logo_path": null,
                      "metadata_coverage": [],
                      "original_language": "en",
                      "original_title": null,
                      "overview": "  A summer on the coast. ",
                      "popularity": null,
                      "poster_path": null,
                      "primary_backdrop_iid": null,
                      "primary_poster_iid": "00000000-0000-4000-8000-000000000910",
                      "production_companies": [],
                      "production_countries": [],
                      "recommendations": [],
                      "release_date": "2023-01-02",
                      "release_dates": [],
                      "revenue": null,
                      "runtime": 101,
                      "similar": [],
                      "spoken_languages": [],
                      "status": null,
                      "tagline": null,
                      "title": "Harbour",
                      "translations": [],
                      "videos": [],
                      "vote_average": 7.5,
                      "vote_count": null
                    },
                    "endpoint": "/movies/1",
                    "file": {
                      "created_at": "2023-11-14T22:13:20Z",
                      "discovered_at": "2023-11-14T22:13:20Z",
                      "filename": "harbour.mkv",
                      "id": "00000000-0000-4000-8000-0000000000f2",
                      "library_id": "00000000-0000-4000-8000-0000000000a1",
                      "media_file_metadata": null,
                      "media_id": {
                        "Movie": "00000000-0000-4000-8000-000000000110"
                      },
                      "path": "/private/harbour.mkv",
                      "size": 5000
                    },
                    "id": "00000000-0000-4000-8000-000000000110",
                    "library_id": "00000000-0000-4000-8000-0000000000a1",
                    "title": "Harbour",
                    "tmdb_id": 700
                  }
                }
              }
            ],
            "request_id": "00000000-0000-4000-8000-00000000beef",
            "schema_version": 1
          },
          "status": "success"
        }
        """#)

    /// `collection_preview/movies.json`: Complete preview of the catalog library movies. (1151 bytes)
    static let collectionPreview = Answer(path: "collection_preview/movies.json", status: 200, retryAfter: nil,
        sha256: "c9efe0eb96ad4f10673888e812fb1752aebc45a1628ef68ff504733f7525bafd", text: #"""
        {
          "data": {
            "complete": true,
            "normalized_query": {
              "expression": null,
              "filters": {
                "genres": [],
                "library_ids": [
                  "00000000-0000-4000-8000-0000000000a1"
                ],
                "media_type": "movie",
                "rating_range": null,
                "resolution_range": null,
                "watch_status": null,
                "year_range": null
              },
              "search": null,
              "sort": {
                "order": "ascending",
                "primary": "title",
                "secondary": null
              }
            },
            "observation": {
              "authority": {
                "corpus_revision": 11,
                "policy_revision": 7,
                "server_id": "00000000-0000-4000-8000-00000000005e"
              },
              "member_count": 2,
              "ordered_membership_hash": "v1:8765d60e5ddb4698a5768e60f025bb51b5c9e5079331c0c8cc3c7b9c6e74c26c",
              "query_hash": "v1:0ced59a9fdaa750155ac8f8892e173eb2d8a369fa41fd1c791fe24740f40fa5f"
            },
            "sample": [
              {
                "Movie": "00000000-0000-4000-8000-000000000101"
              },
              {
                "Movie": "00000000-0000-4000-8000-000000000102"
              }
            ],
            "schema_version": 1,
            "warnings": []
          },
          "status": "success"
        }
        """#)

    /// `collection_authoring/v1.json`: Atomic edits and ordering without terminal resolution. (509 bytes)
    static let collectionActions = Answer(path: "collection_authoring/v1.json", status: 200, retryAfter: nil,
        sha256: "9bda58e12c18165658bbcfc4b0e98777b68ef056d5ce1c40b64b301a5c61936b", text: #"""
        {
          "data": {
            "atomic_edit_v1": true,
            "browse_query_v1": true,
            "live_order_intent_v1": true,
            "live_order_v1": true,
            "max_batch_edits": 512,
            "max_query_members": 100000,
            "schema_version": 1,
            "supported_media_types": [
              "movie",
              "series",
              "episode"
            ],
            "supported_search_modes": [
              "exact_fields_v1"
            ],
            "supported_sorts": [
              "title",
              "release_date"
            ],
            "terminal_operation_resolution_v1": false
          },
          "status": "success"
        }
        """#)

    /// `collection_edits/restricted.json`: Complete manual snapshot including an opaque restricted entry. (1282 bytes)
    static let collectionEdit = Answer(path: "collection_edits/restricted.json", status: 200, retryAfter: nil,
        sha256: "b61494314e09d4f6b3e7e5dff80fba3475b6a778dc543ff0fca4515b01349b1e", text: #"""
        {
          "data": {
            "complete": true,
            "items": [
              {
                "availability": "available",
                "item_key": "key-1",
                "media_id": {
                  "Movie": "00000000-0000-4000-8000-000000000101"
                },
                "position": 0,
                "title": "Arrival"
              },
              {
                "availability": "restricted",
                "item_key": "opaque",
                "media_id": null,
                "position": 1,
                "title": null
              }
            ],
            "observation": {
              "authority": {
                "corpus_revision": 11,
                "policy_revision": 7,
                "server_id": "00000000-0000-4000-8000-00000000005e"
              },
              "definition_revision": 19,
              "live_version": null,
              "member_count": 2,
              "ordered_membership_hash": "v1:f72bfbdd2ff4ac0ccff6f0cce889ecd3bcff0edc7aa6273e48e7456600603c96"
            },
            "schema_version": 1,
            "state": {
              "authority": {
                "corpus_revision": 11,
                "policy_revision": 7,
                "server_id": "00000000-0000-4000-8000-00000000005e"
              },
              "collection_id": "00000000-0000-4000-8000-0000000000b1",
              "definition": {
                "kind": "manual"
              },
              "definition_revision": 19,
              "duplicate_policy": "deduplicate_media",
              "schema_version": 1,
              "title": "Weekend"
            }
          },
          "status": "success"
        }
        """#)

    /// `collections/personal.json`: Personal directory with a private row for a different user. (2777 bytes)
    static let collectionDirectory = Answer(path: "collections/personal.json", status: 200, retryAfter: nil,
        sha256: "17e32e3b17d921d9a7babae53e8d669211e665838eced6a3aefcda7e27fa9a08", text: #"""
        {
          "data": {
            "collections": [
              {
                "artwork": {
                  "poster_iid": "00000000-0000-4000-8000-0000000000e1",
                  "source": "manual"
                },
                "description": "Something short",
                "duplicate_policy": "deduplicate_media",
                "identity": {
                  "id": "00000000-0000-4000-8000-0000000000b1",
                  "stable_key": "collection:00000000-0000-4000-8000-0000000000b1"
                },
                "item_count": 4,
                "kind": "manual",
                "materialization": {
                  "item_count": 0,
                  "schema_version": 1,
                  "state": "not_materialized",
                  "total_count": 0,
                  "visible_count": 0
                },
                "media_scope": {
                  "type": "all"
                },
                "owner": {
                  "owner_type": "user",
                  "user_id": "00000000-0000-4000-8000-000000000acc"
                },
                "presentation": "grid",
                "provenance": {
                  "source": "manual"
                },
                "scope": "user",
                "source": "manual",
                "theme": {
                  "prefer_backdrop": false
                },
                "timestamps": {
                  "created_at": "2023-11-14T22:13:20Z",
                  "updated_at": "2023-11-14T22:13:20Z"
                },
                "title": "Weekend",
                "version": {
                  "contract_version": 1,
                  "revision": 19
                },
                "visibility": "private"
              },
              {
                "artwork": {
                  "poster_iid": "00000000-0000-4000-8000-0000000000e1",
                  "source": "manual"
                },
                "description": "Something short",
                "duplicate_policy": "deduplicate_media",
                "identity": {
                  "id": "00000000-0000-4000-8000-0000000000b2",
                  "stable_key": "collection:00000000-0000-4000-8000-0000000000b2"
                },
                "item_count": 4,
                "kind": "manual",
                "materialization": {
                  "item_count": 0,
                  "schema_version": 1,
                  "state": "not_materialized",
                  "total_count": 0,
                  "visible_count": 0
                },
                "media_scope": {
                  "type": "all"
                },
                "owner": {
                  "owner_type": "user",
                  "user_id": "00000000-0000-4000-8000-0000000000a0"
                },
                "presentation": "grid",
                "provenance": {
                  "source": "manual"
                },
                "scope": "user",
                "source": "manual",
                "theme": {
                  "prefer_backdrop": false
                },
                "timestamps": {
                  "created_at": "2023-11-14T22:13:20Z",
                  "updated_at": "2023-11-14T22:13:20Z"
                },
                "title": "Private to another user",
                "version": {
                  "contract_version": 1,
                  "revision": 19
                },
                "visibility": "private"
              }
            ],
            "page": {
              "limit": 250,
              "total": 2
            }
          },
          "status": "success"
        }
        """#)

    /// `collection_items/normal.json`: Revision-bound members including an unavailable episode. (1773 bytes)
    static let collectionItems = Answer(path: "collection_items/normal.json", status: 200, retryAfter: nil,
        sha256: "62783d30811cafdd224d0cd62ef80ae9fa2e74eae2bf9e40c04e86ff264ce124", text: #"""
        {
          "data": {
            "collection_id": "00000000-0000-4000-8000-0000000000b1",
            "items": [
              {
                "availability": {
                  "status": "available"
                },
                "item_key": "movie:00000000-0000-4000-8000-000000000101",
                "media_id": {
                  "Movie": "00000000-0000-4000-8000-000000000101"
                },
                "media_type": "movie",
                "position": 0,
                "subtitle": "2016",
                "title": "Arrival"
              },
              {
                "availability": {
                  "status": "available"
                },
                "item_key": "series:00000000-0000-4000-8000-000000000201",
                "media_id": {
                  "Series": "00000000-0000-4000-8000-000000000201"
                },
                "media_type": "series",
                "position": 1,
                "title": "Winter"
              },
              {
                "availability": {
                  "status": "available"
                },
                "item_key": "season:00000000-0000-4000-8000-000000000301",
                "media_id": {
                  "Season": "00000000-0000-4000-8000-000000000301"
                },
                "media_type": "season",
                "position": 2,
                "title": "Season 1"
              },
              {
                "availability": {
                  "status": "unavailable"
                },
                "item_key": "episode:00000000-0000-4000-8000-000000000401",
                "media_id": {
                  "Episode": "00000000-0000-4000-8000-000000000401"
                },
                "media_type": "episode",
                "position": 3,
                "title": "Unavailable snapshot"
              }
            ],
            "materialization": {
              "item_count": 0,
              "schema_version": 1,
              "state": "not_materialized",
              "total_count": 0,
              "visible_count": 0
            },
            "page": {
              "limit": 250,
              "total": 4
            },
            "version": {
              "contract_version": 1,
              "revision": 19
            }
          },
          "status": "success"
        }
        """#)

    /// `discover/suggestions.json`: Explicit run with separate catalog facts and model interpretation. (5275 bytes)
    static let discoverSuggestions = Answer(path: "discover/suggestions.json", status: 200, retryAfter: nil,
        sha256: "7b205b99de130c429551a34fdd5ffafdceb6a972ebec3816ca3334f4427c7b9c", text: #"""
        {
          "data": {
            "error": null,
            "proposal": {
              "candidates": [],
              "choices": [
                {
                  "card": {
                    "id": "series:00000000-0000-4000-8000-000000000201",
                    "library_id": "00000000-0000-4000-8000-0000000000a2",
                    "media": {
                      "Series": {
                        "created_at": "2023-11-14T22:13:20Z",
                        "details": {
                          "alternative_titles": [],
                          "available_episodes": null,
                          "available_seasons": null,
                          "backdrop_path": null,
                          "cast": [],
                          "content_rating": null,
                          "content_ratings": [],
                          "crew": [],
                          "episode_groups": [],
                          "episode_run_time": [],
                          "external_ids": {
                            "facebook_id": null,
                            "freebase_id": null,
                            "freebase_mid": null,
                            "imdb_id": null,
                            "instagram_id": null,
                            "tiktok_id": null,
                            "tvdb_id": null,
                            "twitter_id": null,
                            "wikidata_id": null,
                            "youtube_id": null
                          },
                          "first_air_date": "2021-12-01",
                          "genres": [],
                          "homepage": null,
                          "id": 400,
                          "images": {
                            "backdrops": [],
                            "logos": [],
                            "posters": [],
                            "stills": []
                          },
                          "in_production": null,
                          "keywords": [],
                          "last_air_date": null,
                          "logo_path": null,
                          "metadata_coverage": [],
                          "name": "Winter",
                          "networks": [],
                          "number_of_episodes": null,
                          "number_of_seasons": null,
                          "origin_countries": [],
                          "original_language": null,
                          "original_name": null,
                          "overview": null,
                          "popularity": null,
                          "poster_path": null,
                          "primary_backdrop_iid": null,
                          "primary_poster_iid": "00000000-0000-4000-8000-0000000000c1",
                          "production_companies": [],
                          "production_countries": [],
                          "recommendations": [],
                          "release_dates": [],
                          "similar": [],
                          "spoken_languages": [],
                          "status": null,
                          "tagline": null,
                          "translations": [],
                          "videos": [],
                          "vote_average": null,
                          "vote_count": null
                        },
                        "discovered_at": "2023-11-14T22:13:20Z",
                        "endpoint": "/series/1",
                        "id": "00000000-0000-4000-8000-000000000201",
                        "library_id": "00000000-0000-4000-8000-0000000000a2",
                        "title": "Winter",
                        "tmdb_id": 400
                      }
                    },
                    "media_id": {
                      "Series": "00000000-0000-4000-8000-000000000201"
                    },
                    "poster_iid": "00000000-0000-4000-8000-0000000000c1",
                    "poster_path": "/poster.jpg",
                    "subtitle": "Series",
                    "title": "Winter",
                    "year": 2021
                  },
                  "evidence_reference": "work-1",
                  "facts": [
                    "Series from 2021"
                  ],
                  "interpretation": "A wintry setting.",
                  "media_id": {
                    "Series": "00000000-0000-4000-8000-000000000201"
                  },
                  "title": "Winter",
                  "uncertain": false
                }
              ],
              "corpus_revision": 11,
              "coverage": {
                "candidate_works": 9,
                "complete": false,
                "eligible_works": 12,
                "scanned_works": 20
              },
              "id": "00000000-0000-4000-8000-000000000901",
              "model": "example",
              "notices": [
                "Some titles had no description."
              ],
              "owner_id": "00000000-0000-4000-8000-000000000acc",
              "policy_revision": 7,
              "reference_context": [],
              "request": {
                "filters": {
                  "available_only": true,
                  "exclude_media_ids": [],
                  "genres_any": [],
                  "max_runtime_minutes": null,
                  "max_year": null,
                  "media_kinds": [],
                  "min_year": null
                },
                "language": null,
                "library_ids": [],
                "pinned_media_ids": [],
                "pipeline": {
                  "classifier_enabled": true,
                  "max_evaluated_candidates": 4096,
                  "planner_profile": "luna",
                  "selector_profile": "luna"
                },
                "prompt": "Winter series",
                "reference_media_ids": [],
                "request_id": "00000000-0000-4000-8000-000000000abc",
                "target_count": 8,
                "use_watch_history": false
              },
              "run_id": "00000000-0000-4000-8000-000000000902",
              "selection_contract_version": 2,
              "server_id": "00000000-0000-4000-8000-00000000005e"
            },
            "proposal_id": "00000000-0000-4000-8000-000000000901",
            "run_id": "00000000-0000-4000-8000-000000000902",
            "status": "succeeded"
          },
          "status": "success"
        }
        """#)

    /// `search/series_matches.json`: Series group with a stronger episode match and a continuation. (7072 bytes)
    static let searchSeries = Answer(path: "search/series_matches.json", status: 200, retryAfter: nil,
        sha256: "c2c8ccc99f1ab0cc5be503dbca01e389df1cf8c81dd16e9560b88f2b1d7cae93", text: #"""
        {
          "data": {
            "group_type": "series",
            "groups": [
              {
                "card": {
                  "id": "series:00000000-0000-4000-8000-000000000201",
                  "library_id": "00000000-0000-4000-8000-0000000000a2",
                  "media": {
                    "Series": {
                      "created_at": "2023-11-14T22:13:20Z",
                      "details": {
                        "alternative_titles": [],
                        "available_episodes": null,
                        "available_seasons": null,
                        "backdrop_path": null,
                        "cast": [],
                        "content_rating": null,
                        "content_ratings": [],
                        "crew": [],
                        "episode_groups": [],
                        "episode_run_time": [],
                        "external_ids": {
                          "facebook_id": null,
                          "freebase_id": null,
                          "freebase_mid": null,
                          "imdb_id": null,
                          "instagram_id": null,
                          "tiktok_id": null,
                          "tvdb_id": null,
                          "twitter_id": null,
                          "wikidata_id": null,
                          "youtube_id": null
                        },
                        "first_air_date": "2021-12-01",
                        "genres": [],
                        "homepage": null,
                        "id": 400,
                        "images": {
                          "backdrops": [],
                          "logos": [],
                          "posters": [],
                          "stills": []
                        },
                        "in_production": null,
                        "keywords": [],
                        "last_air_date": null,
                        "logo_path": null,
                        "metadata_coverage": [],
                        "name": "Winter",
                        "networks": [],
                        "number_of_episodes": null,
                        "number_of_seasons": null,
                        "origin_countries": [],
                        "original_language": null,
                        "original_name": null,
                        "overview": null,
                        "popularity": null,
                        "poster_path": null,
                        "primary_backdrop_iid": null,
                        "primary_poster_iid": "00000000-0000-4000-8000-0000000000c1",
                        "production_companies": [],
                        "production_countries": [],
                        "recommendations": [],
                        "release_dates": [],
                        "similar": [],
                        "spoken_languages": [],
                        "status": null,
                        "tagline": null,
                        "translations": [],
                        "videos": [],
                        "vote_average": null,
                        "vote_count": null
                      },
                      "discovered_at": "2023-11-14T22:13:20Z",
                      "endpoint": "/series/1",
                      "id": "00000000-0000-4000-8000-000000000201",
                      "library_id": "00000000-0000-4000-8000-0000000000a2",
                      "title": "Winter",
                      "tmdb_id": 400
                    }
                  },
                  "media_id": {
                    "Series": "00000000-0000-4000-8000-000000000201"
                  },
                  "poster_iid": "00000000-0000-4000-8000-0000000000c1",
                  "poster_path": "/poster.jpg",
                  "subtitle": "Series",
                  "title": "Winter",
                  "year": 2021
                },
                "episodes": [
                  {
                    "card": {
                      "id": "episode:00000000-0000-4000-8000-000000000401",
                      "library_id": "00000000-0000-4000-8000-0000000000a2",
                      "media": {
                        "Episode": {
                          "created_at": "2023-11-14T22:13:20Z",
                          "details": {
                            "air_date": null,
                            "cast": [],
                            "content_ratings": [],
                            "crew": [],
                            "episode_number": 0,
                            "external_ids": {
                              "facebook_id": null,
                              "freebase_id": null,
                              "freebase_mid": null,
                              "imdb_id": null,
                              "instagram_id": null,
                              "tiktok_id": null,
                              "tvdb_id": null,
                              "twitter_id": null,
                              "wikidata_id": null,
                              "youtube_id": null
                            },
                            "guest_stars": [],
                            "id": 0,
                            "images": {
                              "backdrops": [],
                              "logos": [],
                              "posters": [],
                              "stills": []
                            },
                            "keywords": [],
                            "metadata_coverage": [],
                            "name": "\#u{1f3a5} Cafe\#u{301} Noir",
                            "overview": null,
                            "primary_still_iid": "00000000-0000-4000-8000-0000000000c2",
                            "production_code": null,
                            "runtime": null,
                            "season_number": 0,
                            "still_path": null,
                            "translations": [],
                            "videos": [],
                            "vote_average": null,
                            "vote_count": null
                          },
                          "discovered_at": "2023-11-14T22:13:20Z",
                          "endpoint": "/episodes/1",
                          "episode_number": 1,
                          "file": {
                            "created_at": "2023-11-14T22:13:20Z",
                            "discovered_at": "2023-11-14T22:13:20Z",
                            "filename": "sample.mkv",
                            "id": "00000000-0000-4000-8000-0000000000f1",
                            "library_id": "00000000-0000-4000-8000-0000000000a2",
                            "media_file_metadata": null,
                            "media_id": {
                              "Episode": "00000000-0000-4000-8000-000000000401"
                            },
                            "path": "sample.mkv",
                            "size": 8192
                          },
                          "id": "00000000-0000-4000-8000-000000000401",
                          "library_id": "00000000-0000-4000-8000-0000000000a2",
                          "season_id": "00000000-0000-4000-8000-000000000301",
                          "season_number": 1,
                          "series_id": "00000000-0000-4000-8000-000000000201",
                          "tmdb_series_id": 400
                        }
                      },
                      "media_id": {
                        "Episode": "00000000-0000-4000-8000-000000000401"
                      },
                      "poster_iid": "00000000-0000-4000-8000-0000000000c2",
                      "poster_path": "/still.jpg",
                      "subtitle": "S01E01",
                      "title": "\#u{1f3a5} Cafe\#u{301} Noir",
                      "year": 2021
                    },
                    "matched": {
                      "field": "title",
                      "label": "Title match",
                      "tier": "prefix"
                    }
                  }
                ],
                "id": "series:00000000-0000-4000-8000-000000000201",
                "primary_match": {
                  "field": "cast",
                  "label": "Cast: Caro No",
                  "tier": "strong_fuzzy"
                },
                "total_matching_episodes": 1
              }
            ],
            "next_cursor": "7b7d",
            "policy_revision": 7,
            "total_groups": 2
          },
          "status": "success"
        }
        """#)

    /// `media_references/visible_and_missing.json`: Missing movie and series plus a visible season and episode. (4825 bytes)
    static let mediaReferences = Answer(path: "media_references/visible_and_missing.json", status: 200, retryAfter: nil,
        sha256: "473cc04c8619c1e191f33535a77972976803bb0b79dc1ff9e3e07803629e39f4", text: #"""
        {
          "data": {
            "authority": {
              "account_id": "00000000-0000-4000-8000-000000000acc",
              "corpus_revision": 11,
              "policy_revision": 7,
              "server_id": "00000000-0000-4000-8000-00000000005e"
            },
            "items": [
              {
                "library_id": null,
                "media_id": {
                  "Movie": "00000000-0000-4000-8000-000000000101"
                },
                "reference": null
              },
              {
                "library_id": null,
                "media_id": {
                  "Series": "00000000-0000-4000-8000-000000000202"
                },
                "reference": null
              },
              {
                "library_id": "00000000-0000-4000-8000-0000000000a2",
                "media_id": {
                  "Season": "00000000-0000-4000-8000-000000000301"
                },
                "reference": {
                  "Season": {
                    "created_at": "2023-11-14T22:13:20Z",
                    "details": {
                      "air_date": null,
                      "episode_count": 0,
                      "external_ids": {
                        "facebook_id": null,
                        "freebase_id": null,
                        "freebase_mid": null,
                        "imdb_id": null,
                        "instagram_id": null,
                        "tiktok_id": null,
                        "tvdb_id": null,
                        "twitter_id": null,
                        "wikidata_id": null,
                        "youtube_id": null
                      },
                      "id": 0,
                      "images": {
                        "backdrops": [],
                        "logos": [],
                        "posters": [],
                        "stills": []
                      },
                      "keywords": [],
                      "name": "",
                      "overview": null,
                      "poster_path": null,
                      "primary_poster_iid": null,
                      "runtime": null,
                      "season_number": 0,
                      "translations": [],
                      "videos": []
                    },
                    "discovered_at": "2023-11-14T22:13:20Z",
                    "endpoint": "/seasons/1",
                    "id": "00000000-0000-4000-8000-000000000301",
                    "library_id": "00000000-0000-4000-8000-0000000000a2",
                    "season_number": 1,
                    "series_id": "00000000-0000-4000-8000-000000000201",
                    "tmdb_series_id": 400
                  }
                }
              },
              {
                "library_id": "00000000-0000-4000-8000-0000000000a2",
                "media_id": {
                  "Episode": "00000000-0000-4000-8000-000000000401"
                },
                "reference": {
                  "Episode": {
                    "created_at": "2023-11-14T22:13:20Z",
                    "details": {
                      "air_date": null,
                      "cast": [],
                      "content_ratings": [],
                      "crew": [],
                      "episode_number": 0,
                      "external_ids": {
                        "facebook_id": null,
                        "freebase_id": null,
                        "freebase_mid": null,
                        "imdb_id": null,
                        "instagram_id": null,
                        "tiktok_id": null,
                        "tvdb_id": null,
                        "twitter_id": null,
                        "wikidata_id": null,
                        "youtube_id": null
                      },
                      "guest_stars": [],
                      "id": 0,
                      "images": {
                        "backdrops": [],
                        "logos": [],
                        "posters": [],
                        "stills": []
                      },
                      "keywords": [],
                      "metadata_coverage": [],
                      "name": "",
                      "overview": null,
                      "primary_still_iid": null,
                      "production_code": null,
                      "runtime": null,
                      "season_number": 0,
                      "still_path": null,
                      "translations": [],
                      "videos": [],
                      "vote_average": null,
                      "vote_count": null
                    },
                    "discovered_at": "2023-11-14T22:13:20Z",
                    "endpoint": "/episodes/1",
                    "episode_number": 1,
                    "file": {
                      "created_at": "2023-11-14T22:13:20Z",
                      "discovered_at": "2023-11-14T22:13:20Z",
                      "filename": "sample.mkv",
                      "id": "00000000-0000-4000-8000-0000000000f1",
                      "library_id": "00000000-0000-4000-8000-0000000000a2",
                      "media_file_metadata": null,
                      "media_id": {
                        "Episode": "00000000-0000-4000-8000-000000000401"
                      },
                      "path": "sample.mkv",
                      "size": 8192
                    },
                    "id": "00000000-0000-4000-8000-000000000401",
                    "library_id": "00000000-0000-4000-8000-0000000000a2",
                    "season_id": "00000000-0000-4000-8000-000000000301",
                    "season_number": 1,
                    "series_id": "00000000-0000-4000-8000-000000000201",
                    "tmdb_series_id": 400
                  }
                }
              }
            ],
            "request_id": "00000000-0000-4000-8000-00000000beef",
            "schema_version": 1
          },
          "status": "success"
        }
        """#)

    /// `home_capabilities/source_aware.json`: Capabilities choosing the source-aware read with channel resume cards. (651 bytes)
    static let homeCapabilitiesSourceAware = Answer(path: "home_capabilities/source_aware.json", status: 200, retryAfter: nil,
        sha256: "b592c7d8a6b91ab0738118d073b920964fc34b43f47b55efd95b8b1814cbaa38", text: #"""
        {
          "data": {
            "artwork": {
              "source_metadata_version": 1,
              "version": 1
            },
            "discovery_progress": null,
            "history": {
              "import_version": 1,
              "version": 1
            },
            "home": {
              "channel_resume_version": 1,
              "row_sources": {
                "channels": {
                  "layout_version": 2,
                  "read_version": 2,
                  "summary_window_limit": 20,
                  "version": 1
                },
                "max_attached_collections": 16,
                "max_rows": 34,
                "version": 1
              },
              "version": 1
            },
            "schema_version": 1,
            "server_id": "00000000-0000-4000-8000-00000000005e"
          },
          "status": "success"
        }
        """#)

    /// `home_capabilities/legacy_home.json`: Capabilities of a server with only the legacy Home. (217 bytes)
    static let homeCapabilitiesLegacyHome = Answer(path: "home_capabilities/legacy_home.json", status: 200, retryAfter: nil,
        sha256: "bf71eb6ccd700fabbb1b453093d64232e827bb3b8aac8297a4657370778e3b3a", text: #"""
        {
          "data": {
            "discovery_progress": null,
            "history": null,
            "home": {
              "version": 1
            },
            "schema_version": 1,
            "server_id": "00000000-0000-4000-8000-00000000005e"
          },
          "status": "success"
        }
        """#)

    /// `home_capabilities/newer_row_sources.json`: Capabilities whose row sources are a newer version: the legacy read. (495 bytes)
    static let homeCapabilitiesNewerRowSources = Answer(path: "home_capabilities/newer_row_sources.json", status: 200, retryAfter: nil,
        sha256: "e422a732467e653b079b3096e4556f8b590acde9420dc4c0dd0c7a9fb194add7", text: #"""
        {
          "data": {
            "artwork": {
              "source_metadata_version": 1,
              "version": 1
            },
            "discovery_progress": null,
            "history": {
              "import_version": 1,
              "version": 1
            },
            "home": {
              "channel_resume_version": 2,
              "row_sources": {
                "max_attached_collections": 0,
                "max_rows": 0,
                "version": 2
              },
              "version": 1
            },
            "schema_version": 1,
            "server_id": "00000000-0000-4000-8000-00000000005e"
          },
          "status": "success"
        }
        """#)

    /// `home_capabilities/no_home.json`: Capabilities without a Home service. (323 bytes)
    static let homeCapabilitiesNoHome = Answer(path: "home_capabilities/no_home.json", status: 200, retryAfter: nil,
        sha256: "19a7879e4abb170773aec263ae9a2242d314ea1837d062954030091cb63908af", text: #"""
        {
          "data": {
            "artwork": {
              "source_metadata_version": 1,
              "version": 1
            },
            "discovery_progress": null,
            "history": {
              "import_version": 1,
              "version": 1
            },
            "home": null,
            "schema_version": 1,
            "server_id": "00000000-0000-4000-8000-00000000005e"
          },
          "status": "success"
        }
        """#)

    /// `home_sources/every_row.json`: A source-aware Home with every row kind and state. (11641 bytes)
    static let homeSourcesEveryRow = Answer(path: "home_sources/every_row.json", status: 200, retryAfter: nil,
        sha256: "449f52fb33a352e89ac6314110f42ba6cca86eb736107c1cb4aca46facb1f2d3", text: #"""
        {
          "data": {
            "authority": {
              "corpus_revision": 11,
              "policy_revision": 7
            },
            "catalog_revision": "lab-v1:catalog-7",
            "catalog_status": "ready",
            "channel_slots": [
              {
                "backdrop": {
                  "crop": {
                    "height": 10000,
                    "width": 9000,
                    "x": 500,
                    "y": 0
                  },
                  "iid": "00000000-0000-4000-8000-0000000000b3",
                  "image_source": {
                    "category": "backdrop",
                    "kind": "catalog"
                  },
                  "origin": "selected"
                },
                "channel_id": "00000000-0000-4000-8000-0000000000c3",
                "continue_index": 1,
                "duration_ms": 120000,
                "kind": "finite",
                "position_ms": 30000,
                "poster": {
                  "crop": {
                    "height": 10000,
                    "width": 9000,
                    "x": 500,
                    "y": 0
                  },
                  "iid": "00000000-0000-4000-8000-0000000000a3",
                  "image_source": {
                    "category": "poster",
                    "kind": "catalog"
                  },
                  "origin": "selected"
                },
                "session_id": "00000000-0000-4000-8000-0000000000d3",
                "session_revision": 7,
                "title": "Weekend films"
              },
              {
                "channel_id": "00000000-0000-4000-8000-0000000000c1",
                "continue_index": null,
                "duration_ms": null,
                "kind": "personal",
                "position_ms": 0,
                "poster": {
                  "crop": {
                    "height": 10000,
                    "width": 10000,
                    "x": 0,
                    "y": 0
                  },
                  "iid": "00000000-0000-4000-8000-0000000000a1",
                  "image_source": {
                    "kind": "attached_blob"
                  },
                  "origin": "uploaded"
                },
                "session_id": "00000000-0000-4000-8000-0000000000d1",
                "session_revision": 1,
                "title": "Following"
              },
              {
                "channel_id": "00000000-0000-4000-8000-0000000000c2",
                "continue_index": null,
                "duration_ms": null,
                "kind": "personal",
                "position_ms": 0,
                "session_id": "00000000-0000-4000-8000-0000000000d2",
                "session_revision": 1,
                "title": "Shorts"
              }
            ],
            "channels_config_v1": {
              "config": {
                "channel_ids": [
                  "00000000-0000-4000-8000-0000000000c1",
                  "00000000-0000-4000-8000-0000000000c3",
                  "00000000-0000-4000-8000-0000000000c2"
                ],
                "version": 1
              },
              "state": "configured"
            },
            "continue_channel_ids": [
              "00000000-0000-4000-8000-0000000000c3"
            ],
            "layout_revision": 4,
            "row_sources": {
              "channels": {
                "layout_version": 2,
                "read_version": 2,
                "summary_window_limit": 20,
                "version": 1
              },
              "max_attached_collections": 16,
              "max_rows": 34,
              "version": 1
            },
            "rows": [
              {
                "can_copy": false,
                "collection_id": null,
                "definition_revision": null,
                "evaluated_at": "2026-12-05T19:46:45Z",
                "hidden": false,
                "items": [
                  {
                    "backdrop_iid": "00000000-0000-4000-8000-00000000b101",
                    "id": "movie:00000000-0000-4000-8000-000000000101",
                    "media_id": {
                      "Movie": "00000000-0000-4000-8000-000000000101"
                    },
                    "media_type": "movie",
                    "playback": {
                      "hint": "resume",
                      "target_media_id": "00000000-0000-4000-8000-000000000101",
                      "target_media_type": "movie"
                    },
                    "poster_iid": "00000000-0000-4000-8000-000000009101",
                    "ratings": {
                      "audience": 7.5
                    },
                    "release_date": "2019-05-03",
                    "release_year": 2019,
                    "runtime_minutes": 104,
                    "title": "Arrival",
                    "watch": {
                      "duration_seconds": 5400.0,
                      "last_watched_epoch_seconds": 1796400000,
                      "position_seconds": 1800.0,
                      "progress": 0.33333334,
                      "state": "in_progress"
                    }
                  },
                  {
                    "id": "series:00000000-0000-4000-8000-000000000201",
                    "media_id": {
                      "Series": "00000000-0000-4000-8000-000000000201"
                    },
                    "media_type": "series",
                    "playback": {
                      "hint": "next_episode",
                      "target_media_id": "00000000-0000-4000-8000-000000000401",
                      "target_media_type": "episode"
                    },
                    "poster_iid": "00000000-0000-4000-8000-000000009201",
                    "ratings": {
                      "audience": 7.5
                    },
                    "release_date": "2019-05-03",
                    "release_year": 2019,
                    "runtime_minutes": 104,
                    "subtitle": "S2 E4",
                    "title": "Severance",
                    "watch": {
                      "duration_seconds": 5400.0,
                      "last_watched_epoch_seconds": 1796400000,
                      "position_seconds": 0.0,
                      "progress": 0.0,
                      "state": "unwatched"
                    }
                  }
                ],
                "kind": "continue_watching",
                "pinned": true,
                "position": 0,
                "reason": null,
                "row_key": "continue_watching",
                "source": {
                  "kind": "operational"
                },
                "state": "ready",
                "title": "Continue watching",
                "unavailable_reason": null
              },
              {
                "can_copy": false,
                "collection_id": null,
                "definition_revision": null,
                "evaluated_at": null,
                "hidden": false,
                "items": [],
                "kind": "channels",
                "pinned": false,
                "position": 1,
                "reason": null,
                "row_key": "channels",
                "source": {
                  "channel_ids": [
                    "00000000-0000-4000-8000-0000000000c1",
                    "00000000-0000-4000-8000-0000000000c2"
                  ],
                  "kind": "channels",
                  "version": 1
                },
                "state": "ready",
                "title": "Channels",
                "unavailable_reason": null
              },
              {
                "can_copy": true,
                "collection_id": "00000000-0000-4000-8000-0000000000ca",
                "definition_revision": "lab-v1:recently-added",
                "evaluated_at": "2026-12-05T19:46:46Z",
                "hidden": false,
                "items": [
                  {
                    "id": "movie:00000000-0000-4000-8000-000000000102",
                    "media_id": {
                      "Movie": "00000000-0000-4000-8000-000000000102"
                    },
                    "media_type": "movie",
                    "playback": {
                      "hint": "play",
                      "target_media_id": "00000000-0000-4000-8000-000000000102",
                      "target_media_type": "movie"
                    },
                    "poster_iid": "00000000-0000-4000-8000-000000009102",
                    "ratings": {
                      "audience": 7.5,
                      "critic": 9.1
                    },
                    "reason": "Recently added",
                    "release_date": "2019-05-03",
                    "release_year": 2019,
                    "runtime_minutes": 104,
                    "title": "Paddington 2",
                    "watch": {
                      "last_watched_epoch_seconds": 1796300000,
                      "progress": 1.0,
                      "state": "completed"
                    }
                  },
                  {
                    "id": "series:00000000-0000-4000-8000-000000000202",
                    "media_id": {
                      "Series": "00000000-0000-4000-8000-000000000202"
                    },
                    "media_type": "series",
                    "poster_iid": "00000000-0000-4000-8000-000000009202",
                    "ratings": {
                      "audience": 7.5
                    },
                    "release_date": "2019-05-03",
                    "release_year": 2019,
                    "runtime_minutes": 104,
                    "title": "Andor"
                  }
                ],
                "kind": "collection",
                "pinned": false,
                "position": 2,
                "reason": "New in your libraries",
                "row_key": "recently_added",
                "source": {
                  "definition_revision": "lab-v1:recently-added",
                  "kind": "catalog"
                },
                "state": "ready",
                "title": "Recently added",
                "unavailable_reason": null
              },
              {
                "can_copy": false,
                "collection_id": "00000000-0000-4000-8000-0000000000c0",
                "definition_revision": "3",
                "evaluated_at": "2026-12-05T19:46:41Z",
                "hidden": false,
                "items": [
                  {
                    "id": "season:00000000-0000-4000-8000-000000000301",
                    "media_id": {
                      "Season": "00000000-0000-4000-8000-000000000301"
                    },
                    "media_type": "season",
                    "poster_iid": "00000000-0000-4000-8000-000000009301",
                    "ratings": {
                      "audience": 7.5
                    },
                    "release_date": "2019-05-03",
                    "release_year": 2019,
                    "runtime_minutes": 104,
                    "title": "Season 1"
                  },
                  {
                    "backdrop_iid": "00000000-0000-4000-8000-00000000b401",
                    "id": "episode:00000000-0000-4000-8000-000000000401",
                    "media_id": {
                      "Episode": "00000000-0000-4000-8000-000000000401"
                    },
                    "media_type": "episode",
                    "playback": {
                      "hint": "play",
                      "target_media_id": "00000000-0000-4000-8000-000000000401",
                      "target_media_type": "episode"
                    },
                    "poster_iid": "00000000-0000-4000-8000-000000009401",
                    "ratings": {
                      "audience": 7.5
                    },
                    "release_date": "2019-05-03",
                    "release_year": 2019,
                    "runtime_minutes": 104,
                    "title": "Hello, Ms. Cobel"
                  }
                ],
                "kind": "collection",
                "pinned": false,
                "position": 3,
                "reason": null,
                "row_key": "collection_000000000000400080000000000000c0",
                "source": {
                  "collection_id": "00000000-0000-4000-8000-0000000000c0",
                  "definition_revision": 3,
                  "evaluated_at": "2026-12-05T19:46:41Z",
                  "kind": "collection",
                  "membership_fingerprint": "lab-v1:members",
                  "rule_hash": "lab-v1:rule",
                  "window_limit": 20
                },
                "state": "ready",
                "title": "Office dramas",
                "unavailable_reason": null
              },
              {
                "can_copy": true,
                "collection_id": null,
                "definition_revision": null,
                "evaluated_at": null,
                "hidden": true,
                "items": [],
                "kind": "collection",
                "pinned": false,
                "position": 4,
                "reason": "You have not started these",
                "row_key": "unwatched_series",
                "state": "hidden",
                "title": "Series to start",
                "unavailable_reason": null
              },
              {
                "can_copy": true,
                "collection_id": "00000000-0000-4000-8000-0000000000cb",
                "definition_revision": "lab-v1:top-rated",
                "evaluated_at": null,
                "hidden": false,
                "items": [],
                "kind": "collection",
                "pinned": false,
                "position": 5,
                "reason": "Rated highly by audiences",
                "row_key": "top_rated",
                "source": {
                  "definition_revision": "lab-v1:top-rated",
                  "kind": "catalog"
                },
                "state": "unavailable",
                "title": "Top rated",
                "unavailable_reason": "home_evaluation_timeout"
              }
            ],
            "schema_version": 2,
            "server_id": "00000000-0000-4000-8000-00000000005e",
            "suggestions": {
              "enrollment": "pending",
              "recommended_row_keys": [
                "recently_added",
                "top_rated"
              ],
              "version": 1
            },
            "taste": {
              "enabled": false,
              "supported": false
            }
          },
          "status": "success"
        }
        """#)

    /// `home_sources/no_channels_saved.json`: A source-aware Home with no saved Channels configuration. (3466 bytes)
    static let homeSourcesNoChannelsSaved = Answer(path: "home_sources/no_channels_saved.json", status: 200, retryAfter: nil,
        sha256: "2ec14464f73f1dd7bc074941c4ae0b3227827d6fb0dc02640eaef9e9504148d9", text: #"""
        {
          "data": {
            "authority": {
              "corpus_revision": 11,
              "policy_revision": 7
            },
            "catalog_revision": "lab-v1:catalog-7",
            "catalog_status": "ready",
            "channels_config_v1": {
              "state": "not_configured"
            },
            "layout_revision": 4,
            "row_sources": {
              "channels": {
                "layout_version": 2,
                "read_version": 2,
                "summary_window_limit": 20,
                "version": 1
              },
              "max_attached_collections": 16,
              "max_rows": 34,
              "version": 1
            },
            "rows": [
              {
                "can_copy": false,
                "collection_id": null,
                "definition_revision": null,
                "evaluated_at": "2026-12-05T19:46:45Z",
                "hidden": false,
                "items": [],
                "kind": "continue_watching",
                "pinned": true,
                "position": 0,
                "reason": null,
                "row_key": "continue_watching",
                "source": {
                  "kind": "operational"
                },
                "state": "empty",
                "title": "Continue watching",
                "unavailable_reason": null
              },
              {
                "can_copy": true,
                "collection_id": "00000000-0000-4000-8000-0000000000ca",
                "definition_revision": "lab-v1:recently-added",
                "evaluated_at": "2026-12-05T19:46:46Z",
                "hidden": false,
                "items": [
                  {
                    "id": "movie:00000000-0000-4000-8000-000000000102",
                    "media_id": {
                      "Movie": "00000000-0000-4000-8000-000000000102"
                    },
                    "media_type": "movie",
                    "playback": {
                      "hint": "play",
                      "target_media_id": "00000000-0000-4000-8000-000000000102",
                      "target_media_type": "movie"
                    },
                    "poster_iid": "00000000-0000-4000-8000-000000009102",
                    "ratings": {
                      "audience": 7.5,
                      "critic": 9.1
                    },
                    "reason": "Recently added",
                    "release_date": "2019-05-03",
                    "release_year": 2019,
                    "runtime_minutes": 104,
                    "title": "Paddington 2",
                    "watch": {
                      "last_watched_epoch_seconds": 1796300000,
                      "progress": 1.0,
                      "state": "completed"
                    }
                  },
                  {
                    "id": "series:00000000-0000-4000-8000-000000000202",
                    "media_id": {
                      "Series": "00000000-0000-4000-8000-000000000202"
                    },
                    "media_type": "series",
                    "poster_iid": "00000000-0000-4000-8000-000000009202",
                    "ratings": {
                      "audience": 7.5
                    },
                    "release_date": "2019-05-03",
                    "release_year": 2019,
                    "runtime_minutes": 104,
                    "title": "Andor"
                  }
                ],
                "kind": "collection",
                "pinned": false,
                "position": 1,
                "reason": "New in your libraries",
                "row_key": "recently_added",
                "source": {
                  "definition_revision": "lab-v1:recently-added",
                  "kind": "catalog"
                },
                "state": "ready",
                "title": "Recently added",
                "unavailable_reason": null
              }
            ],
            "schema_version": 2,
            "server_id": "00000000-0000-4000-8000-00000000005e",
            "suggestions": {
              "enrollment": "skipped",
              "recommended_row_keys": [
                "recently_added",
                "top_rated"
              ],
              "version": 1
            },
            "taste": {
              "enabled": false,
              "supported": false
            }
          },
          "status": "success"
        }
        """#)

    /// `home_legacy/legacy.json`: A legacy (schema 1) Home. (7992 bytes)
    static let homeLegacy = Answer(path: "home_legacy/legacy.json", status: 200, retryAfter: nil,
        sha256: "55f9d61288d5f2caec4d36e1f0d0899928c46c6b9df131722528c1e087b9c9c4", text: #"""
        {
          "data": {
            "authority": {
              "corpus_revision": 11,
              "policy_revision": 7
            },
            "catalog_revision": "lab-v1:catalog-7",
            "catalog_status": "ready",
            "layout_revision": 4,
            "row_sources": {
              "channels": {
                "layout_version": 2,
                "read_version": 2,
                "summary_window_limit": 20,
                "version": 1
              },
              "max_attached_collections": 16,
              "max_rows": 33,
              "version": 1
            },
            "rows": [
              {
                "can_copy": false,
                "collection_id": null,
                "definition_revision": null,
                "evaluated_at": "2026-12-05T19:46:45Z",
                "hidden": false,
                "items": [
                  {
                    "backdrop_iid": "00000000-0000-4000-8000-00000000b101",
                    "id": "movie:00000000-0000-4000-8000-000000000101",
                    "media_id": {
                      "Movie": "00000000-0000-4000-8000-000000000101"
                    },
                    "media_type": "movie",
                    "playback": {
                      "hint": "resume",
                      "target_media_id": "00000000-0000-4000-8000-000000000101",
                      "target_media_type": "movie"
                    },
                    "poster_iid": "00000000-0000-4000-8000-000000009101",
                    "ratings": {
                      "audience": 7.5
                    },
                    "release_date": "2019-05-03",
                    "release_year": 2019,
                    "runtime_minutes": 104,
                    "title": "Arrival",
                    "watch": {
                      "duration_seconds": 5400.0,
                      "last_watched_epoch_seconds": 1796400000,
                      "position_seconds": 1800.0,
                      "progress": 0.33333334,
                      "state": "in_progress"
                    }
                  },
                  {
                    "id": "series:00000000-0000-4000-8000-000000000201",
                    "media_id": {
                      "Series": "00000000-0000-4000-8000-000000000201"
                    },
                    "media_type": "series",
                    "playback": {
                      "hint": "next_episode",
                      "target_media_id": "00000000-0000-4000-8000-000000000401",
                      "target_media_type": "episode"
                    },
                    "poster_iid": "00000000-0000-4000-8000-000000009201",
                    "ratings": {
                      "audience": 7.5
                    },
                    "release_date": "2019-05-03",
                    "release_year": 2019,
                    "runtime_minutes": 104,
                    "subtitle": "S2 E4",
                    "title": "Severance",
                    "watch": {
                      "duration_seconds": 5400.0,
                      "last_watched_epoch_seconds": 1796400000,
                      "position_seconds": 0.0,
                      "progress": 0.0,
                      "state": "unwatched"
                    }
                  }
                ],
                "kind": "continue_watching",
                "pinned": true,
                "position": 0,
                "reason": null,
                "row_key": "continue_watching",
                "source": {
                  "kind": "operational"
                },
                "state": "ready",
                "title": "Continue watching",
                "unavailable_reason": null
              },
              {
                "can_copy": true,
                "collection_id": "00000000-0000-4000-8000-0000000000ca",
                "definition_revision": "lab-v1:recently-added",
                "evaluated_at": "2026-12-05T19:46:46Z",
                "hidden": false,
                "items": [
                  {
                    "id": "movie:00000000-0000-4000-8000-000000000102",
                    "media_id": {
                      "Movie": "00000000-0000-4000-8000-000000000102"
                    },
                    "media_type": "movie",
                    "playback": {
                      "hint": "play",
                      "target_media_id": "00000000-0000-4000-8000-000000000102",
                      "target_media_type": "movie"
                    },
                    "poster_iid": "00000000-0000-4000-8000-000000009102",
                    "ratings": {
                      "audience": 7.5,
                      "critic": 9.1
                    },
                    "reason": "Recently added",
                    "release_date": "2019-05-03",
                    "release_year": 2019,
                    "runtime_minutes": 104,
                    "title": "Paddington 2",
                    "watch": {
                      "last_watched_epoch_seconds": 1796300000,
                      "progress": 1.0,
                      "state": "completed"
                    }
                  },
                  {
                    "id": "series:00000000-0000-4000-8000-000000000202",
                    "media_id": {
                      "Series": "00000000-0000-4000-8000-000000000202"
                    },
                    "media_type": "series",
                    "poster_iid": "00000000-0000-4000-8000-000000009202",
                    "ratings": {
                      "audience": 7.5
                    },
                    "release_date": "2019-05-03",
                    "release_year": 2019,
                    "runtime_minutes": 104,
                    "title": "Andor"
                  }
                ],
                "kind": "collection",
                "pinned": false,
                "position": 1,
                "reason": "New in your libraries",
                "row_key": "recently_added",
                "source": {
                  "definition_revision": "lab-v1:recently-added",
                  "kind": "catalog"
                },
                "state": "ready",
                "title": "Recently added",
                "unavailable_reason": null
              },
              {
                "can_copy": false,
                "collection_id": "00000000-0000-4000-8000-0000000000c0",
                "definition_revision": "3",
                "evaluated_at": "2026-12-05T19:46:41Z",
                "hidden": false,
                "items": [
                  {
                    "id": "season:00000000-0000-4000-8000-000000000301",
                    "media_id": {
                      "Season": "00000000-0000-4000-8000-000000000301"
                    },
                    "media_type": "season",
                    "poster_iid": "00000000-0000-4000-8000-000000009301",
                    "ratings": {
                      "audience": 7.5
                    },
                    "release_date": "2019-05-03",
                    "release_year": 2019,
                    "runtime_minutes": 104,
                    "title": "Season 1"
                  },
                  {
                    "backdrop_iid": "00000000-0000-4000-8000-00000000b401",
                    "id": "episode:00000000-0000-4000-8000-000000000401",
                    "media_id": {
                      "Episode": "00000000-0000-4000-8000-000000000401"
                    },
                    "media_type": "episode",
                    "playback": {
                      "hint": "play",
                      "target_media_id": "00000000-0000-4000-8000-000000000401",
                      "target_media_type": "episode"
                    },
                    "poster_iid": "00000000-0000-4000-8000-000000009401",
                    "ratings": {
                      "audience": 7.5
                    },
                    "release_date": "2019-05-03",
                    "release_year": 2019,
                    "runtime_minutes": 104,
                    "title": "Hello, Ms. Cobel"
                  }
                ],
                "kind": "collection",
                "pinned": false,
                "position": 2,
                "reason": null,
                "row_key": "collection_000000000000400080000000000000c0",
                "source": {
                  "collection_id": "00000000-0000-4000-8000-0000000000c0",
                  "definition_revision": 3,
                  "evaluated_at": "2026-12-05T19:46:41Z",
                  "kind": "collection",
                  "membership_fingerprint": "lab-v1:members",
                  "rule_hash": "lab-v1:rule",
                  "window_limit": 20
                },
                "state": "ready",
                "title": "Office dramas",
                "unavailable_reason": null
              },
              {
                "can_copy": true,
                "collection_id": null,
                "definition_revision": null,
                "evaluated_at": null,
                "hidden": true,
                "items": [],
                "kind": "collection",
                "pinned": false,
                "position": 3,
                "reason": "You have not started these",
                "row_key": "unwatched_series",
                "state": "hidden",
                "title": "Series to start",
                "unavailable_reason": null
              }
            ],
            "schema_version": 1,
            "server_id": "00000000-0000-4000-8000-00000000005e",
            "suggestions": {
              "enrollment": "configured",
              "recommended_row_keys": [
                "recently_added",
                "top_rated"
              ],
              "version": 1
            },
            "taste": {
              "enabled": false,
              "supported": false
            }
          },
          "status": "success"
        }
        """#)

    /// `home_legacy/unconfigured_catalog.json`: A legacy Home whose catalog is not configured. (1335 bytes)
    static let homeLegacyUnconfiguredCatalog = Answer(path: "home_legacy/unconfigured_catalog.json", status: 200, retryAfter: nil,
        sha256: "2054a0c8687a436e0e53e6102adcb7af7ba1220e9660c6cfd97dcba2a770a8cb", text: #"""
        {
          "data": {
            "authority": {
              "corpus_revision": 11,
              "policy_revision": 7
            },
            "catalog_revision": "lab-v1:catalog-7",
            "catalog_status": "unconfigured",
            "layout_revision": 4,
            "row_sources": {
              "channels": {
                "layout_version": 2,
                "read_version": 2,
                "summary_window_limit": 20,
                "version": 1
              },
              "max_attached_collections": 16,
              "max_rows": 33,
              "version": 1
            },
            "rows": [
              {
                "can_copy": false,
                "collection_id": null,
                "definition_revision": null,
                "evaluated_at": "2026-12-05T19:46:45Z",
                "hidden": false,
                "items": [],
                "kind": "continue_watching",
                "pinned": true,
                "position": 0,
                "reason": null,
                "row_key": "continue_watching",
                "source": {
                  "kind": "operational"
                },
                "state": "empty",
                "title": "Continue watching",
                "unavailable_reason": null
              }
            ],
            "schema_version": 1,
            "server_id": "00000000-0000-4000-8000-00000000005e",
            "suggestions": {
              "enrollment": "pending",
              "recommended_row_keys": [
                "recently_added",
                "top_rated"
              ],
              "version": 1
            },
            "taste": {
              "enabled": false,
              "supported": false
            }
          },
          "status": "success"
        }
        """#)

    /// `catalog_index/all_libraries.json`: An all-libraries index over two libraries (movies and a series), with its normalized query and observation. (2080 bytes)
    static let catalogIndexAllLibraries = Answer(path: "catalog_index/all_libraries.json", status: 200, retryAfter: nil,
        sha256: "f85094ab16e85ad2106cd5dcebcc0adbbcf63da5a7273b11d1936dcaec15679d", text: #"""
        {
          "data": {
            "complete": true,
            "counts": {
              "movies": {
                "matched": 2,
                "total": 2
              },
              "series": {
                "matched": 1,
                "total": 1
              }
            },
            "items": [
              {
                "library_id": "00000000-0000-4000-8000-0000000000a1",
                "media_id": {
                  "Movie": "00000000-0000-4000-8000-000000000101"
                }
              },
              {
                "library_id": "00000000-0000-4000-8000-0000000000a2",
                "media_id": {
                  "Series": "00000000-0000-4000-8000-000000000201"
                }
              },
              {
                "library_id": "00000000-0000-4000-8000-0000000000a1",
                "media_id": {
                  "Movie": "00000000-0000-4000-8000-000000000102"
                }
              }
            ],
            "movies": [
              0,
              2
            ],
            "normalized_query": {
              "expression": null,
              "filters": {
                "genres": [],
                "library_ids": [
                  "00000000-0000-4000-8000-0000000000a1",
                  "00000000-0000-4000-8000-0000000000a2"
                ],
                "media_type": null,
                "rating_range": null,
                "resolution_range": null,
                "watch_status": null,
                "year_range": null
              },
              "search": null,
              "sort": {
                "order": "ascending",
                "primary": "title",
                "secondary": null
              }
            },
            "observation": {
              "authority": {
                "corpus_revision": 11,
                "policy_revision": 7,
                "server_id": "00000000-0000-4000-8000-00000000005e"
              },
              "member_count": 3,
              "ordered_membership_hash": "v1:cadf97e27b853ab6acc5e003a0af96786ae4bf502e00d8673f614036bd3c7d5b",
              "query_hash": "v1:34707675bf6b7b1030a9b8690b4564324f2e49099fe254f0d14b022ce17f2a4a"
            },
            "request_id": "00000000-0000-4000-8000-00000000beef",
            "schema_version": 1,
            "series": [
              1
            ],
            "stamp": {
              "account_id": "00000000-0000-4000-8000-000000000acc",
              "catalog_sequence": 42,
              "corpus_revision": 11,
              "policy_revision": 7,
              "server_id": "00000000-0000-4000-8000-00000000005e",
              "watch_sequence": 9
            }
          },
          "status": "success"
        }
        """#)

    /// `catalog_index/no_readable_library.json`: The index of an account that may read no library. (667 bytes)
    static let catalogIndexNoReadableLibrary = Answer(path: "catalog_index/no_readable_library.json", status: 200, retryAfter: nil,
        sha256: "f7bcf54f0121ecc7157085ffb7521b8624d147fdf2f5d85f3335baa894046f40", text: #"""
        {
          "data": {
            "complete": true,
            "counts": {
              "movies": {
                "matched": 0,
                "total": 0
              },
              "series": {
                "matched": 0,
                "total": 0
              }
            },
            "items": [],
            "movies": [],
            "normalized_query": null,
            "observation": null,
            "request_id": "00000000-0000-4000-8000-00000000bef0",
            "schema_version": 1,
            "series": [],
            "stamp": {
              "account_id": "00000000-0000-4000-8000-000000000acc",
              "catalog_sequence": 42,
              "corpus_revision": 11,
              "policy_revision": 7,
              "server_id": "00000000-0000-4000-8000-00000000005e",
              "watch_sequence": 9
            }
          },
          "status": "success"
        }
        """#)

    /// `catalog_index_library/movies.json`: One library's index: library …a1's movies for the default query, with its normalized query and observation. (1850 bytes)
    static let catalogIndexLibraryMovies = Answer(path: "catalog_index_library/movies.json", status: 200, retryAfter: nil,
        sha256: "1f0e719594b0f6daacd88a6d46e5b7ff208f3f26ba64042163f37b905b4e9955", text: #"""
        {
          "data": {
            "complete": true,
            "counts": {
              "movies": {
                "matched": 2,
                "total": 2
              },
              "series": {
                "matched": 0,
                "total": 0
              }
            },
            "items": [
              {
                "library_id": "00000000-0000-4000-8000-0000000000a1",
                "media_id": {
                  "Movie": "00000000-0000-4000-8000-000000000101"
                }
              },
              {
                "library_id": "00000000-0000-4000-8000-0000000000a1",
                "media_id": {
                  "Movie": "00000000-0000-4000-8000-000000000102"
                }
              }
            ],
            "movies": [
              0,
              1
            ],
            "normalized_query": {
              "expression": null,
              "filters": {
                "genres": [],
                "library_ids": [
                  "00000000-0000-4000-8000-0000000000a1"
                ],
                "media_type": "movie",
                "rating_range": null,
                "resolution_range": null,
                "watch_status": null,
                "year_range": null
              },
              "search": null,
              "sort": {
                "order": "ascending",
                "primary": "title",
                "secondary": null
              }
            },
            "observation": {
              "authority": {
                "corpus_revision": 11,
                "policy_revision": 7,
                "server_id": "00000000-0000-4000-8000-00000000005e"
              },
              "member_count": 2,
              "ordered_membership_hash": "v1:8765d60e5ddb4698a5768e60f025bb51b5c9e5079331c0c8cc3c7b9c6e74c26c",
              "query_hash": "v1:0ced59a9fdaa750155ac8f8892e173eb2d8a369fa41fd1c791fe24740f40fa5f"
            },
            "request_id": "00000000-0000-4000-8000-00000000bef1",
            "schema_version": 1,
            "series": [],
            "stamp": {
              "account_id": "00000000-0000-4000-8000-000000000acc",
              "catalog_sequence": 42,
              "corpus_revision": 11,
              "policy_revision": 7,
              "server_id": "00000000-0000-4000-8000-00000000005e",
              "watch_sequence": 9
            }
          },
          "status": "success"
        }
        """#)

    /// `catalog_index_capabilities/current.json`: The index capabilities this server sends: every sort and filter mode, both reads. (718 bytes)
    static let catalogIndexCapabilitiesCurrent = Answer(path: "catalog_index_capabilities/current.json", status: 200, retryAfter: nil,
        sha256: "c10c13b300743f7ebc0e1b4c6bf5b4f0854f75f3f692830c76be1053252d3bdf", text: #"""
        {
          "data": {
            "all_libraries_v1": true,
            "card_summaries_v1": true,
            "home_row_windows_v1": true,
            "library_scoped_indices_v1": true,
            "max_members": 100000,
            "schema_version": 1,
            "supported_filter_modes": [
              "media_type",
              "genres_any",
              "year_range",
              "rating_range",
              "resolution_range",
              "watch_status",
              "title_overview_search",
              "content_ratings_any"
            ],
            "supported_sorts": [
              "title",
              "date_added",
              "created_at",
              "release_date",
              "last_watched",
              "rating",
              "runtime",
              "popularity",
              "bitrate",
              "file_size",
              "content_rating",
              "resolution"
            ]
          },
          "status": "success"
        }
        """#)

    /// `catalog_index_capabilities/all_libraries_only.json`: Index capabilities of a server from before library-scoped indices: the all-libraries read only. (615 bytes)
    static let catalogIndexCapabilitiesAllLibrariesOnly = Answer(path: "catalog_index_capabilities/all_libraries_only.json", status: 200, retryAfter: nil,
        sha256: "b6aa4c89c8422f3b67598b00358cde699416fa18a29f7e244b47dae4d866d703", text: #"""
        {
          "data": {
            "all_libraries_v1": true,
            "max_members": 100000,
            "schema_version": 1,
            "supported_filter_modes": [
              "media_type",
              "genres_any",
              "year_range",
              "rating_range",
              "resolution_range",
              "watch_status",
              "title_overview_search",
              "content_ratings_any"
            ],
            "supported_sorts": [
              "title",
              "date_added",
              "created_at",
              "release_date",
              "last_watched",
              "rating",
              "runtime",
              "popularity",
              "bitrate",
              "file_size",
              "content_rating",
              "resolution"
            ]
          },
          "status": "success"
        }
        """#)

    /// `errors/catalog_index_preparing.json`: The 409 `catalog_index_preparing` refusal, with `Retry-After: 1`. (150 bytes)
    static let errorCatalogIndexPreparing = Answer(path: "errors/catalog_index_preparing.json", status: 409, retryAfter: "1",
        sha256: "ffb0639c7e54d486c2d607bdff14696dfe867e86831ae50bfe4722bed680443a", text: #"""
        {
          "error": {
            "code": "catalog_index_preparing",
            "message": "catalog_index_preparing",
            "retry_after_seconds": 1,
            "status": 409
          }
        }
        """#)

    /// `errors/reason_token.json`: A 409 whose reason is the token `index_changed`. (71 bytes)
    static let errorReasonToken = Answer(path: "errors/reason_token.json", status: 409, retryAfter: nil,
        sha256: "a8104a9de6177dd0b2f3eca641112c8713b03467b93537b6dc1bc6ef12eeeda5", text: #"""
        {
          "error": {
            "message": "index_changed",
            "status": 409
          }
        }
        """#)

    /// `errors/reason_prose.json`: A 404 whose reason is prose. (73 bytes)
    static let errorReasonProse = Answer(path: "errors/reason_prose.json", status: 404, retryAfter: nil,
        sha256: "e4af352a3eb753fd8daeaa66b583899affc200c5779b42f887fd239a77bd05b8", text: #"""
        {
          "error": {
            "message": "Media not found",
            "status": 404
          }
        }
        """#)

    /// `media_progress/in_progress.json`: Progress of an item a quarter watched. (197 bytes)
    static let mediaProgressInProgress = Answer(path: "media_progress/in_progress.json", status: 200, retryAfter: nil,
        sha256: "71a819d829dd996462c22750e570510c606f872e54f74e1f951f4c3cab59e9ee", text: #"""
        {
          "data": {
            "duration": 7200.0,
            "is_completed": false,
            "media_id": "00000000-0000-4000-8000-000000000401",
            "percentage": 25.0,
            "position": 1800.0
          },
          "status": "success"
        }
        """#)

    /// `media_progress/completed_without_progress.json`: An item completed without stored progress (0/0, 100%). (191 bytes)
    static let mediaProgressCompletedWithoutProgress = Answer(path: "media_progress/completed_without_progress.json", status: 200, retryAfter: nil,
        sha256: "64c63816e7de22a0fa4edd7d679c690f6d8e767dc3655abf96c43de5b429eed5", text: #"""
        {
          "data": {
            "duration": 0.0,
            "is_completed": true,
            "media_id": "00000000-0000-4000-8000-000000000401",
            "percentage": 100.0,
            "position": 0.0
          },
          "status": "success"
        }
        """#)

    /// `media_progress/unknown_duration.json`: Progress with no known duration: a null percentage. (192 bytes)
    static let mediaProgressUnknownDuration = Answer(path: "media_progress/unknown_duration.json", status: 200, retryAfter: nil,
        sha256: "d94754ff2e4c30d3471be064371781bd5a5b6fae752499286d52aece6e95c09a", text: #"""
        {
          "data": {
            "duration": 0.0,
            "is_completed": false,
            "media_id": "00000000-0000-4000-8000-000000000401",
            "percentage": null,
            "position": 30.0
          },
          "status": "success"
        }
        """#)

    /// `media_progress/no_progress.json`: An item with neither progress nor a completion (`data: null`). (42 bytes)
    static let mediaProgressNone = Answer(path: "media_progress/no_progress.json", status: 200, retryAfter: nil,
        sha256: "b9bcf30a2ec5a0d5f7ab4b2db2a61e7102ae421e8d151c438319b17ac760d89d", text: #"""
        {
          "data": null,
          "status": "success"
        }
        """#)

    /// `series_watch/started.json`: A series partway through its first season, resuming S1E3. (1241 bytes)
    static let seriesWatchStarted = Answer(path: "series_watch/started.json", status: 200, retryAfter: nil,
        sha256: "f431fbe6495157d807b04b46324498dbe46c28db3d2c9267769e82172350b2f5", text: #"""
        {
          "data": {
            "in_progress": 1,
            "next_episode": {
              "key": {
                "episode_number": 3,
                "season_number": 1,
                "tmdb_series_id": 95396
              },
              "playable_media_id": "00000000-0000-4000-8000-000000000403",
              "reason": "resume_in_progress"
            },
            "seasons": {
              "1": {
                "episodes": {
                  "1": {
                    "state": "completed"
                  },
                  "2": {
                    "state": "completed"
                  },
                  "3": {
                    "progress": 0.4,
                    "state": "in_progress"
                  },
                  "4": {
                    "state": "unwatched"
                  }
                },
                "in_progress": 1,
                "is_completed": false,
                "key": {
                  "season_number": 1,
                  "tmdb_series_id": 95396
                },
                "total": 9,
                "watched": 2
              },
              "2": {
                "episodes": {
                  "1": {
                    "state": "unwatched"
                  }
                },
                "in_progress": 0,
                "is_completed": false,
                "key": {
                  "season_number": 2,
                  "tmdb_series_id": 95396
                },
                "total": 10,
                "watched": 0
              }
            },
            "tmdb_series_id": 95396,
            "total_episodes": 19,
            "watched": 2
          },
          "status": "success"
        }
        """#)

    /// `series_watch/finished.json`: A finished series with no next episode. (554 bytes)
    static let seriesWatchFinished = Answer(path: "series_watch/finished.json", status: 200, retryAfter: nil,
        sha256: "d9e491ef2cde748f47e4ab769c818a57884eba21797dd4c4a92a867697bf1fd5", text: #"""
        {
          "data": {
            "in_progress": 0,
            "next_episode": null,
            "seasons": {
              "1": {
                "episodes": {
                  "1": {
                    "state": "completed"
                  },
                  "2": {
                    "state": "completed"
                  }
                },
                "in_progress": 0,
                "is_completed": true,
                "key": {
                  "season_number": 1,
                  "tmdb_series_id": 95396
                },
                "total": 2,
                "watched": 2
              }
            },
            "tmdb_series_id": 95396,
            "total_episodes": 2,
            "watched": 2
          },
          "status": "success"
        }
        """#)

    /// `next_episode/resume.json`: The next episode, S1E3, resuming. (246 bytes)
    static let nextEpisodeResume = Answer(path: "next_episode/resume.json", status: 200, retryAfter: nil,
        sha256: "663f96012c9311373acffd232b930f0dd476eecc6758472c6bc91f09b332c1f9", text: #"""
        {
          "data": {
            "key": {
              "episode_number": 3,
              "season_number": 1,
              "tmdb_series_id": 95396
            },
            "playable_media_id": "00000000-0000-4000-8000-000000000403",
            "reason": "resume_in_progress"
          },
          "status": "success"
        }
        """#)

    /// `next_episode/none.json`: A series with no next episode (`data: null`). (42 bytes)
    static let nextEpisodeNone = Answer(path: "next_episode/none.json", status: 200, retryAfter: nil,
        sha256: "b9bcf30a2ec5a0d5f7ab4b2db2a61e7102ae421e8d151c438319b17ac760d89d", text: #"""
        {
          "data": null,
          "status": "success"
        }
        """#)

    /// Every answer above, for the byte check.
    static let all: [Answer] = [
        playbackOriginal,
        playbackConverted,
        playbackElsewhere,
        catalogDirectory,
        catalogMusic,
        catalogAudio,
        adminScans,
        adminLibraries,
        adminSecurity,
        adminUsers,
        adminRoles,
        adminPolicy,
        accountDevices,
        accountPermissions,
        accountPreferences,
        channelPreview,
        seriesReference,
        channelCapabilities,
        channelLegacy,
        channelDirectory,
        channelMode,
        channelForecast,
        movieReference,
        collectionPreview,
        collectionActions,
        collectionEdit,
        collectionDirectory,
        collectionItems,
        discoverSuggestions,
        searchSeries,
        mediaReferences,
        homeCapabilitiesSourceAware,
        homeCapabilitiesLegacyHome,
        homeCapabilitiesNewerRowSources,
        homeCapabilitiesNoHome,
        homeSourcesEveryRow,
        homeSourcesNoChannelsSaved,
        homeLegacy,
        homeLegacyUnconfiguredCatalog,
        catalogIndexAllLibraries,
        catalogIndexNoReadableLibrary,
        catalogIndexLibraryMovies,
        catalogIndexCapabilitiesCurrent,
        catalogIndexCapabilitiesAllLibrariesOnly,
        errorCatalogIndexPreparing,
        errorReasonToken,
        errorReasonProse,
        mediaProgressInProgress,
        mediaProgressCompletedWithoutProgress,
        mediaProgressUnknownDuration,
        mediaProgressNone,
        seriesWatchStarted,
        seriesWatchFinished,
        nextEpisodeResume,
        nextEpisodeNone,
    ]
}

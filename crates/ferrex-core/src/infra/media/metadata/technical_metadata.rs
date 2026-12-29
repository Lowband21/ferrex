use crate::error::Result;
use ferrex_transcode::inspect::Chapter;
use std::path::Path;
#[cfg(not(feature = "ffmpeg"))]
use tracing::warn;
#[cfg(feature = "ffmpeg")]
use tracing::{debug, info};

#[cfg(feature = "ffmpeg")]
use crate::error::MediaError;
#[cfg(feature = "ffmpeg")]
use ffmpeg_next as ffmpeg;

#[derive(Debug, Default)]
pub struct TechnicalMetadata {
    pub duration: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub bitrate: Option<u64>,
    pub framerate: Option<f64>,

    // HDR metadata
    pub color_primaries: Option<String>,
    pub color_transfer: Option<String>,
    pub color_space: Option<String>,
    pub bit_depth: Option<u32>,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct TechnicalMetadataExtractor {
    initialized: bool,
}

impl TechnicalMetadataExtractor {
    pub fn new() -> Self {
        Self { initialized: false }
    }

    /// Initialize FFmpeg (call once per application)
    pub fn init(&mut self) -> Result<()> {
        if self.initialized {
            return Ok(());
        }

        #[cfg(feature = "ffmpeg")]
        {
            ffmpeg::init().map_err(MediaError::Ffmpeg)?;
            info!("FFmpeg initialized successfully");
        }

        #[cfg(not(feature = "ffmpeg"))]
        {
            warn!(
                "FFmpeg support is disabled; technical metadata extraction will be skipped"
            );
        }

        self.initialized = true;
        Ok(())
    }

    /// Extract technical metadata using FFmpeg
    pub(super) fn extract_metadata(
        &mut self,
        file_path: &Path,
        include_chapters: bool,
    ) -> Result<(TechnicalMetadata, Option<Vec<Chapter>>)> {
        // Ensure FFmpeg is initialized
        self.init()?;

        #[cfg(not(feature = "ffmpeg"))]
        {
            let _ = (file_path, include_chapters);
            return Ok((TechnicalMetadata::default(), None));
        }

        #[cfg(feature = "ffmpeg")]
        {
            debug!("Opening file with FFmpeg: {}", file_path.display());

            let input =
                ffmpeg::format::input(file_path).map_err(MediaError::Ffmpeg)?;

            let mut technical = TechnicalMetadata::default();

            // Get duration
            if input.duration() != ffmpeg::ffi::AV_NOPTS_VALUE {
                technical.duration = Some(
                    input.duration() as f64 / ffmpeg::ffi::AV_TIME_BASE as f64,
                );
            }

            // Get bitrate
            if input.bit_rate() > 0 {
                technical.bitrate = Some(input.bit_rate() as u64);
            }

            // Find video and audio streams - prioritize main streams over thumbnails
            let mut best_video_stream = None;
            let mut best_video_width = 0;
            let mut fallback_video_stream = None;
            let mut fallback_video_width = 0;
            let mut best_audio_stream = None;

            for (i, stream) in input.streams().enumerate() {
                let codec = ffmpeg::codec::context::Context::from_parameters(
                    stream.parameters(),
                )
                .map_err(MediaError::Ffmpeg)?;

                match codec.medium() {
                    ffmpeg::media::Type::Video => {
                        if let Ok(video) = codec.decoder().video() {
                            let width = video.width();
                            let height = video.height();
                            let codec_name = video
                                .codec()
                                .map(|c| c.name().to_string())
                                .unwrap_or_default();

                            debug!(
                                "Found video stream {} - {}x{} {}",
                                i, width, height, codec_name
                            );

                            // The codec alone cannot distinguish a camera film from
                            // a cover attached to an audio recording.
                            let is_attached_pic = stream.disposition().contains(
                                    ffmpeg::format::stream::Disposition::ATTACHED_PIC,
                                );
                            // Small streams are usually thumbnails, but an SD encode
                            // (e.g. 640x352) has nothing larger, so keep one as fallback
                            let is_small = width < 400 || height < 400;

                            if is_attached_pic {
                                continue;
                            }
                            if !is_small && width > best_video_width {
                                best_video_width = width;
                                best_video_stream = Some((stream, video));
                            } else if is_small && width > fallback_video_width {
                                fallback_video_width = width;
                                fallback_video_stream = Some((stream, video));
                            }
                        }
                    }
                    ffmpeg::media::Type::Audio => {
                        debug!("Found audio stream {}", i);

                        if let Ok(audio) = codec.decoder().audio() {
                            // Use first audio stream (could be improved to select best quality)
                            if best_audio_stream.is_none() {
                                best_audio_stream = Some(audio);
                            }
                        }
                    }
                    _ => {
                        debug!("Found other stream type: {:?}", codec.medium());
                    }
                }
            }

            // Extract metadata from the best video stream
            if let Some((stream, video)) =
                best_video_stream.or(fallback_video_stream)
            {
                technical.width = Some(video.width());
                technical.height = Some(video.height());

                // Get frame rate
                let frame_rate = stream.avg_frame_rate();
                if frame_rate.denominator() != 0 {
                    technical.framerate = Some(
                        frame_rate.numerator() as f64
                            / frame_rate.denominator() as f64,
                    );
                }

                // Get codec name
                if let Some(codec) = video.codec() {
                    technical.video_codec = Some(codec.name().to_string());
                }

                debug!(
                    "Selected video stream: {}x{} {} {} fps",
                    video.width(),
                    video.height(),
                    technical
                        .video_codec
                        .as_ref()
                        .unwrap_or(&"unknown".to_string()),
                    technical.framerate.unwrap_or(0.0)
                );
            }

            // Extract metadata from the best audio stream
            if let Some(audio) = best_audio_stream
                && let Some(codec) = audio.codec()
            {
                technical.audio_codec = Some(codec.name().to_string());
            }

            debug!("Technical metadata extracted: {:?}", technical);
            let chapters = if include_chapters && technical.width.is_some() {
                header_chapters(&input)
            } else {
                None
            };
            Ok((technical, chapters))
        }
    }
}

/// Read only the chapter table already owned by the demuxer. No packets,
/// extra input handles, seeks or additional invocations of FFprobe.
#[cfg(feature = "ffmpeg")]
fn header_chapters(
    input: &ffmpeg::format::context::Input,
) -> Option<Vec<Chapter>> {
    use ferrex_transcode::inspect::{ChapterTicks, chapters_from_ticks};
    use std::{ffi::CStr, ptr};

    // SAFETY: Input owns a live AVFormatContext throughout this read. Its
    // start_time is expressed in AV_TIME_BASE microseconds. Borrowing that
    // value directly avoids guessing the presentation origin from a track.
    let header = unsafe { &*input.as_ptr() };
    let origin = (header.start_time != ffmpeg::ffi::AV_NOPTS_VALUE)
        .then_some(header.start_time);
    let count = header.nb_chapters as usize;
    if count != 0 && header.chapters.is_null() {
        return None;
    }
    chapters_from_ticks(
        origin,
        (0..count).map(|index| {
            // SAFETY: FFmpeg owns nb_chapters entries. No mutation or
            // decoder call occurs until the borrowed table is released.
            let chapter = unsafe { (*header.chapters.add(index)).as_ref()? };
            // SAFETY: av_dict_get accepts a null dictionary and returns
            // either null or a borrowed entry of this same chapter. Decode
            // the NUL-terminated value fallibly, including malformed tags.
            let tag = unsafe {
                ffmpeg::ffi::av_dict_get(
                    chapter.metadata,
                    c"title".as_ptr(),
                    ptr::null(),
                    0,
                )
                .as_ref()
            };
            let title = if let Some(tag) = tag {
                if tag.value.is_null() {
                    return None;
                }
                // SAFETY: The dictionary owns its value for this entire
                // call. chapters_from_ticks copies only validated titles.
                unsafe { CStr::from_ptr(tag.value) }.to_str().ok()?
            } else {
                ""
            };
            Some(ChapterTicks {
                start: chapter.start,
                end: chapter.end,
                numerator: chapter.time_base.num.try_into().ok()?,
                denominator: chapter.time_base.den.try_into().ok()?,
                title,
            })
        }),
    )
}

#[cfg(all(test, feature = "ffmpeg"))]
mod tests {
    use super::*;

    #[test]
    fn open_demuxer_reads_private_chapters_only_when_requested()
    -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("chapters.mkv");
        let table = dir.path().join("chapters.ffmeta");
        std::fs::write(
            &table,
            ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=2000\ntitle=Private name\n\
             [CHAPTER]\nTIMEBASE=1/1000\nSTART=2000\nEND=3000\ntitle=End Credits\n",
        )?;
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=size=64x48:rate=5:duration=3",
                "-f",
                "ffmetadata",
                "-i",
            ])
            .arg(table)
            .args(["-map", "0:v", "-map_chapters", "1", "-c:v", "ffv1"])
            .arg(&file)
            .status()?;
        assert!(status.success());
        let mut reader = TechnicalMetadataExtractor::new();
        let (metadata, rows) = reader.extract_metadata(&file, true)?;
        let rows = rows.expect("a complete container chapter table");
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[1].start_ms, rows[1].end_ms), (2000, 3000));
        assert_eq!(rows[0].title, "Private name");
        assert_eq!(rows[1].title, "End Credits");
        assert!(!format!("{metadata:?} {rows:?}").contains("Private name"));
        assert_eq!(
            ferrex_transcode::inspect::chapter_duration_ms(
                metadata.duration,
                &rows,
            ),
            Some(3000)
        );
        assert_eq!(reader.extract_metadata(&file, false)?.1, None);
        Ok(())
    }
}

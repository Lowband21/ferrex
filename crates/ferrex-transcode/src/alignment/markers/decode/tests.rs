use super::*;

#[tokio::test]
async fn reject_missing_timestamp_discontinuity_and_clock_overrun() {
    let video = "#tb 0: 1/90000\n0, 0, 9000, 4500, 1152, 0x1\n";
    let packet = "1, 0, 800, 160, 320, 0x0\n";
    let valid =
        format!("#tb 1: 1/8000\n{video}{packet}1, 0, 960, 160, 320, 0x2\n");
    let check = |text: String| async move {
        clock(text.as_bytes(), &(100..250), 1152, 2, 3).await
    };
    let result = check(valid.clone()).await.unwrap();
    assert_eq!(result.video, [100]);
    assert_eq!(result.video_end, 150);
    assert_eq!(result.audio_start, Some(100));
    assert_eq!(result.samples, 2);
    assert!(check(packet.into()).await.is_err());
    assert!(check(valid.replace("960", "1030")).await.is_err());
    assert!(check(valid.replace("9000,", "36000,")).await.is_err());
    assert!(
        check(format!("{valid}0, 0, 9000, 4500, 1152, 0x1\n"))
            .await
            .is_err()
    );
    assert!(
        check(format!("{valid}unexpected diagnostic\n"))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn bounded_readers_reject_short_and_excess_records() {
    let parse = |data: &[u8; 2]| data[0];
    assert_eq!(records(&b"abcd"[..], 2, parse).await.unwrap(), b"ac");
    assert_eq!(records(&b"abc"[..], 2, parse).await, Err(Error::Failed));
    assert_eq!(records(&b"abcde"[..], 2, parse).await, Err(Error::TooLarge));
}

/// Neither output processor may wait on the other pipe while occupying
/// the runtime's only blocking slot. Simulate FFmpeg's interleaved writes.
#[test]
fn both_pipes_make_progress_with_one_blocking_thread() {
    use tokio::io::{AsyncWriteExt, duplex};
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .max_blocking_threads(1)
        .build()
        .unwrap()
        .block_on(async {
            let (mut a, first) = duplex(8192);
            let (mut b, second) = duplex(8192);
            let writer = async move {
                for _ in 0..128 {
                    a.write_all(&[1; 16_384]).await.unwrap();
                    b.write_all(&[2; 16_384]).await.unwrap();
                }
            };
            let parse = |packet: &[u8; 512]| packet[0];
            let read = async {
                tokio::join!(
                    writer,
                    records(first, 4096, parse),
                    records(second, 4096, parse)
                )
            };
            let ((), x, y) =
                timeout(Duration::from_secs(5), read).await.unwrap();
            assert_eq!(x.unwrap(), vec![1; 4096]);
            assert_eq!(y.unwrap(), vec![2; 4096]);
        });
}

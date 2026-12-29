//! Small on-device spectrum for the listening screen. No PCM is persisted,
//! sent to a server, or retained between frames. Run on the display side.

use ::core::f32::consts::TAU;

const N: usize = 1024;
const BANDS: usize = 32;

/// Analyze one frame of normalized mono PCM. An unsupported output has no
/// bands. Real silence has 32 zero levels. Keep this distinction in the UI.
pub fn bands(samples: &[f32], rate: u32) -> Vec<f32> {
    if samples.len() != N || !(8_000..=384_000).contains(&rate) {
        return Vec::new();
    }
    let mut x = [(0_f32, 0_f32); N];
    let mean = samples.iter().map(|v| v.clamp(-1., 1.)).sum::<f32>() / N as f32;
    if !mean.is_finite() {
        return Vec::new();
    }
    for (i, sample) in samples.iter().enumerate() {
        let reversed = i.reverse_bits() >> (usize::BITS - N.ilog2());
        let window = 0.5 - 0.5 * (TAU * i as f32 / N as f32).cos();
        x[reversed].0 = (sample.clamp(-1., 1.) - mean) * window;
    }
    for power in 1..=N.ilog2() {
        let width = 1 << power;
        let (sin, cos) = (-TAU / width as f32).sin_cos();
        for group in x.chunks_exact_mut(width) {
            let (mut real, mut imag) = (1., 0.);
            let (front, back) = group.split_at_mut(width / 2);
            for (a, b) in front.iter_mut().zip(back) {
                let r = b.0 * real - b.1 * imag;
                let i = b.1 * real + b.0 * imag;
                *b = (a.0 - r, a.1 - i);
                *a = (a.0 + r, a.1 + i);
                (real, imag) =
                    (real * cos - imag * sin, real * sin + imag * cos);
            }
        }
    }

    // A logarithmic scale for mids and treble, nearly linear for bass
    // where several bands would otherwise fall inside a single bin.
    let step = rate as f32 / N as f32;
    let high = (rate as f32 / 2.).min(18_000.);
    let bend = 350_f32.max(step * 9.);
    let scale = BANDS as f32 / (high / bend).ln_1p();
    let mut levels = vec![0_f32; BANDS];
    for (bin, &(r, i)) in x.iter().enumerate().take(N / 2).skip(1) {
        let frequency = bin as f32 * step;
        if frequency > high {
            break;
        }
        let band = (scale * (frequency / bend).ln_1p()) as usize;
        let index = band.min(BANDS - 1);
        let magnitude = r.hypot(i) * (4. / N as f32);
        levels[index] = levels[index].max(magnitude);
    }
    for level in &mut levels {
        *level = (1. + level.max(0.000_01).log10() / 3.).clamp(0., 1.);
    }
    levels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_spectrum_separates_silence_unsupported_and_a_moving_peak() {
        assert!(bands(&[], 48_000).is_empty());
        assert!(bands(&[f32::NAN; N], 48_000).is_empty());
        assert_eq!(bands(&[0.4; N], 44_100), vec![0.; BANDS]);
        let peak = |bin: usize| {
            let wave: Vec<_> = (0..N)
                .map(|n| 0.5 * (TAU * (bin * n) as f32 / N as f32).sin())
                .collect();
            let output = bands(&wave, 48_000);
            let (i, v) = output
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .unwrap();
            assert!(*v > 0.85 && *v < 0.95);
            i
        };
        assert!(peak(5) < peak(22) && peak(22) < peak(200));
    }
}

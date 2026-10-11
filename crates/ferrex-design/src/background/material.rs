use super::{
    CanonicalBackground, GenerateError, HEIGHT, MaterialRecipe, Progress,
    RGBA_BYTES, Result, Stage, TransportedSource, WIDTH, allocate,
    tables::{Q, TRIG_Q, add, cos, md, rd, sin, sub},
};
use sha2::{Digest, Sha256};
use std::num::NonZeroU16;

/// Recolors one immutable transported source without rerunning its fluid solve.
pub struct MaterialJob<'a> {
    source: &'a TransportedSource,
    recipe: MaterialRecipe,
    row: usize,
    normal: Vec<u8>,
    reduced: Vec<u8>,
    normal_hash: Sha256,
    reduced_hash: Sha256,
    failed: bool,
}

impl std::fmt::Debug for MaterialJob<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MaterialJob")
            .field("source_sha256", &self.source.sha256())
            .field("recipe", &self.recipe)
            .field("completed_rows", &self.row)
            .field("failed", &self.failed)
            .finish()
    }
}

impl<'a> MaterialJob<'a> {
    pub fn new(
        source: &'a TransportedSource,
        recipe: &MaterialRecipe,
    ) -> Result<Self> {
        recipe.validate()?;
        Ok(Self {
            source,
            recipe: recipe.clone(),
            row: 0,
            normal: allocate(RGBA_BYTES)?,
            reduced: allocate(RGBA_BYTES)?,
            normal_hash: Sha256::new(),
            reduced_hash: Sha256::new(),
            failed: false,
        })
    }

    pub fn advance(&mut self, max_rows: NonZeroU16) -> Result<Progress> {
        if self.failed {
            return Err(GenerateError::InvalidState);
        }
        for _ in 0..max_rows.get() {
            if self.row == HEIGHT {
                break;
            }
            if let Err(error) = self.advance_row() {
                self.failed = true;
                return Err(error);
            }
            self.row += 1;
        }
        Ok(if self.row == HEIGHT {
            Progress::Complete
        } else {
            Progress::Pending {
                stage: Stage::Material,
                completed_rows: self.row,
                total_rows: HEIGHT,
            }
        })
    }

    pub fn finish(self) -> Result<CanonicalBackground> {
        if self.failed || self.row != HEIGHT {
            return Err(GenerateError::InvalidState);
        }
        Ok(CanonicalBackground {
            material: self.recipe,
            normal_rgba: self.normal,
            reduced_rgba: self.reduced,
            normal_sha256: format!("{:x}", self.normal_hash.finalize()),
            reduced_sha256: format!("{:x}", self.reduced_hash.finalize()),
        })
    }

    /// Buffer capacities including borrowed structure and all frozen tables.
    /// Includes the bundled source to conservatively count resident asset bytes.
    pub fn payload_bytes(&self) -> usize {
        self.source.rgba().len()
            + self.normal.capacity()
            + self.reduced.capacity()
            + RGBA_BYTES
            + 288772
    }

    fn advance_row(&mut self) -> Result<()> {
        let co = cos(self.recipe.hue_turn_u16);
        let si = sin(self.recipe.hue_turn_u16);
        let start = self.row * WIDTH * 4;
        let end = start + WIDTH * 4;
        for offset in (start..end).step_by(4) {
            let rgb = [0, 1, 2]
                .map(|c| i64::from(self.source.rgba()[offset + c]) * Q);
            let rgb = if self.recipe.hue_turn_u16 == 0 {
                rgb
            } else {
                rotate(rgb, co, si)?
            };
            for (c, ink) in [10, 17, 23].into_iter().enumerate() {
                let value = rgb[c].clamp(0, 255 * Q);
                self.normal[offset + c] =
                    rd(add(ink * Q * 78, md(value, 22, 1)?)?, 100 * Q)?
                        .clamp(0, 255) as u8;
                self.reduced[offset + c] =
                    rd(add(ink * Q * 92, md(value, 8, 1)?)?, 100 * Q)?
                        .clamp(0, 255) as u8;
            }
            self.normal[offset + 3] = 255;
            self.reduced[offset + 3] = 255;
        }
        self.normal_hash.update(&self.normal[start..end]);
        self.reduced_hash.update(&self.reduced[start..end]);
        Ok(())
    }
}

fn rotate(rgb: [i64; 3], co: i64, si: i64) -> Result<[i64; 3]> {
    let [r, g, b] = rgb;
    let luma = rd(
        add(add(md(r, 2126, 1)?, md(g, 7152, 1)?)?, md(b, 722, 1)?)?,
        10000,
    )?;
    let cb = md(sub(b, luma)?, 10000, 18556)?;
    let cr = md(sub(r, luma)?, 10000, 15748)?;
    let cb2 = sub(md(cb, co, TRIG_Q)?, md(cr, si, TRIG_Q)?)?;
    let cr2 = add(md(cb, si, TRIG_Q)?, md(cr, co, TRIG_Q)?)?;
    let r2 = add(luma, md(cr2, 15748, 10000)?)?;
    let b2 = add(luma, md(cb2, 18556, 10000)?)?;
    let g2 = rd(
        sub(sub(md(luma, 10000, 1)?, md(r2, 2126, 1)?)?, md(b2, 722, 1)?)?,
        7152,
    )?;
    Ok([r2, g2, b2])
}

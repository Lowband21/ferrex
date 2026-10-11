//! Pure versioned source transport and material coloring for static previews.
//! No image codecs, UI toolkit, persistence, worker or network ownership.
mod material;
mod recipe;
mod source_flow_v1;
mod tables;

pub use material::MaterialJob;
pub use source_flow_v1::StructureJob;

pub use recipe::{
    BackgroundRecipe, MATERIAL_ALGORITHM, MaterialRecipe, SOURCE_RGBA_SHA256,
    STRUCTURE_ALGORITHM, StructureRecipe,
};
use sha2::{Digest, Sha256};
use std::fmt;

pub const WIDTH: usize = 1536;
pub const HEIGHT: usize = 1024;
pub const RGBA_BYTES: usize = WIDTH * HEIGHT * 4;
pub type Result<T> = std::result::Result<T, GenerateError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenerateError {
    InvalidRecipe(&'static str),
    SourceMismatch,
    InvalidState,
    ArithmeticRange,
    Allocation,
}

impl fmt::Display for GenerateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRecipe(reason) => {
                write!(f, "invalid background recipe: {reason}")
            }
            Self::SourceMismatch => f.write_str(
                "canonical source does not match the versioned digest",
            ),
            Self::InvalidState => {
                f.write_str("background job is not complete or has failed")
            }
            Self::ArithmeticRange => f.write_str(
                "background arithmetic exceeded its specified range",
            ),
            Self::Allocation => f.write_str("background allocation failed"),
        }
    }
}
impl std::error::Error for GenerateError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Initialize,
    AdvectVelocity,
    Divergence,
    Pressure,
    Project,
    Displacement,
    Checkpoint,
    Transport,
    Material,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    Pending {
        stage: Stage,
        completed_rows: usize,
        total_rows: usize,
    },
    Complete,
}

/// Validated immutable pixels. Cloning shares the frozen bytes.
#[derive(Clone, Copy)]
pub struct CanonicalSource {
    rgba: &'static [u8],
}

impl fmt::Debug for CanonicalSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CanonicalSource")
            .field("dimensions", &[WIDTH, HEIGHT])
            .field("sha256", &SOURCE_RGBA_SHA256)
            .finish()
    }
}

impl CanonicalSource {
    pub fn bundled() -> Self {
        Self {
            rgba: tables::SOURCE,
        }
    }

    pub fn from_rgba(rgba: Vec<u8>) -> Result<Self> {
        validate_rgba(&rgba)?;
        if sha256(&rgba) != SOURCE_RGBA_SHA256 {
            return Err(GenerateError::SourceMismatch);
        }
        // This version accepts only the bundled digest; reuse its identical bytes.
        Ok(Self::bundled())
    }

    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }
}

/// Compact flow oracle: full interleaved-i64 digest and four cell probes.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FlowCheckpoint {
    pub label: String,
    pub sha256: String,
    /// Cells (0,0), (1,0), (128,72), (255,143), each [u,v,dx,dy].
    pub probes: [[i64; 4]; 4],
}

pub struct TransportedSource {
    pub(crate) recipe: StructureRecipe,
    pub(crate) rgba: Vec<u8>,
    pub(crate) sha256: String,
    pub(crate) checkpoints: Vec<FlowCheckpoint>,
}

impl fmt::Debug for TransportedSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransportedSource")
            .field("recipe", &self.recipe)
            .field("rgba_bytes", &self.rgba.len())
            .field("sha256", &self.sha256)
            .field("checkpoints", &self.checkpoints.len())
            .finish()
    }
}

impl TransportedSource {
    pub fn recipe(&self) -> &StructureRecipe {
        &self.recipe
    }
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
    pub fn checkpoints(&self) -> &[FlowCheckpoint] {
        &self.checkpoints
    }

    /// Restore a trusted saved record only after checking its recorded digest.
    pub fn restore(
        recipe: StructureRecipe,
        rgba: Vec<u8>,
        expected_sha256: &str,
    ) -> Result<Self> {
        recipe.validate()?;
        validate_rgba(&rgba)?;
        let digest = sha256(&rgba);
        if digest != expected_sha256 {
            return Err(GenerateError::SourceMismatch);
        }
        Ok(Self {
            recipe,
            rgba,
            sha256: digest,
            checkpoints: Vec::new(),
        })
    }
}

pub struct CanonicalBackground {
    pub(crate) material: MaterialRecipe,
    pub(crate) normal_rgba: Vec<u8>,
    pub(crate) reduced_rgba: Vec<u8>,
    pub(crate) normal_sha256: String,
    pub(crate) reduced_sha256: String,
}

impl fmt::Debug for CanonicalBackground {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CanonicalBackground")
            .field("material", &self.material)
            .field("normal_bytes", &self.normal_rgba.len())
            .field("reduced_bytes", &self.reduced_rgba.len())
            .field("normal_sha256", &self.normal_sha256)
            .field("reduced_sha256", &self.reduced_sha256)
            .finish()
    }
}

impl CanonicalBackground {
    pub fn material(&self) -> &MaterialRecipe {
        &self.material
    }
    pub fn normal_rgba(&self) -> &[u8] {
        &self.normal_rgba
    }
    pub fn reduced_rgba(&self) -> &[u8] {
        &self.reduced_rgba
    }
    pub fn normal_sha256(&self) -> &str {
        &self.normal_sha256
    }
    pub fn reduced_sha256(&self) -> &str {
        &self.reduced_sha256
    }
    pub fn into_rgba(self) -> (Vec<u8>, Vec<u8>) {
        (self.normal_rgba, self.reduced_rgba)
    }
}

pub fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn validate_rgba(bytes: &[u8]) -> Result<()> {
    if bytes.len() != RGBA_BYTES || bytes.chunks_exact(4).any(|p| p[3] != 255) {
        return Err(GenerateError::SourceMismatch);
    }
    Ok(())
}

fn allocate<T: Default + Clone>(length: usize) -> Result<Vec<T>> {
    let mut values = Vec::new();
    values
        .try_reserve_exact(length)
        .map_err(|_| GenerateError::Allocation)?;
    values.resize(length, T::default());
    Ok(values)
}

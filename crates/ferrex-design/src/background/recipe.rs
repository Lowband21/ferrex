use super::{GenerateError, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const STRUCTURE_ALGORITHM: &str = "ferrex-source-flow-fixed-v1";
pub const MATERIAL_ALGORITHM: &str = "ferrex-source-chroma-fixed-v1";
pub const SOURCE_RGBA_SHA256: &str =
    "3c02e443b7241e4ff297a13ee61b2fca2a439ab5c6440211a1de02c5d8af6fb5";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackgroundRecipe {
    pub schema: u8,
    pub structure: StructureRecipe,
    pub material: MaterialRecipe,
}

impl BackgroundRecipe {
    pub fn new(seed: u32, hue_turn_u16: u16) -> Self {
        Self {
            schema: 1,
            structure: StructureRecipe::new(seed),
            material: MaterialRecipe::new(hue_turn_u16),
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.schema != 1 {
            return Err(GenerateError::InvalidRecipe("unsupported schema"));
        }
        self.structure.validate()?;
        self.material.validate()
    }

    pub fn canonical_json(&self) -> Result<String> {
        self.validate()?;
        Ok(format!(
            "{{\"schema\":1,\"structure\":{},\"material\":{}}}",
            self.structure.canonical_json()?,
            self.material.canonical_json()?,
        ))
    }

    pub fn identity_sha256(&self) -> Result<String> {
        Ok(identity(
            b"ferrex-background-recipe-v1\0",
            &self.canonical_json()?,
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StructureRecipe {
    pub algorithm: String,
    pub seed: String,
    pub source_rgba_sha256: String,
}

impl StructureRecipe {
    pub fn new(seed: u32) -> Self {
        Self {
            algorithm: STRUCTURE_ALGORITHM.into(),
            seed: format!("{seed:08x}"),
            source_rgba_sha256: SOURCE_RGBA_SHA256.into(),
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.algorithm != STRUCTURE_ALGORITHM {
            return Err(GenerateError::InvalidRecipe(
                "unsupported structure algorithm",
            ));
        }
        if self.source_rgba_sha256 != SOURCE_RGBA_SHA256 {
            return Err(GenerateError::SourceMismatch);
        }
        self.seed_value().map(|_| ())
    }

    pub fn seed_value(&self) -> Result<u32> {
        if self.seed.len() != 8
            || !self
                .seed
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(GenerateError::InvalidRecipe(
                "seed must be eight lowercase hexadecimal digits",
            ));
        }
        u32::from_str_radix(&self.seed, 16)
            .map_err(|_| GenerateError::InvalidRecipe("invalid seed"))
    }

    pub fn canonical_json(&self) -> Result<String> {
        self.validate()?;
        Ok(format!(
            "{{\"algorithm\":\"{}\",\"seed\":\"{}\",\"source_rgba_sha256\":\"{}\"}}",
            self.algorithm, self.seed, self.source_rgba_sha256,
        ))
    }

    pub fn identity_sha256(&self) -> Result<String> {
        Ok(identity(
            b"ferrex-background-structure-v1\0",
            &self.canonical_json()?,
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialRecipe {
    pub algorithm: String,
    pub hue_turn_u16: u16,
}

impl MaterialRecipe {
    pub fn new(hue_turn_u16: u16) -> Self {
        Self {
            algorithm: MATERIAL_ALGORITHM.into(),
            hue_turn_u16,
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.algorithm != MATERIAL_ALGORITHM {
            return Err(GenerateError::InvalidRecipe(
                "unsupported material algorithm",
            ));
        }
        Ok(())
    }

    pub fn canonical_json(&self) -> Result<String> {
        self.validate()?;
        Ok(format!(
            "{{\"algorithm\":\"{}\",\"hue_turn_u16\":{}}}",
            self.algorithm, self.hue_turn_u16,
        ))
    }

    pub fn identity_sha256(&self) -> Result<String> {
        Ok(identity(
            b"ferrex-background-material-v1\0",
            &self.canonical_json()?,
        ))
    }
}

fn identity(domain: &[u8], json: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(domain);
    hash.update(json.as_bytes());
    format!("{:x}", hash.finalize())
}

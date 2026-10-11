use ferrex_design::background::{
    BackgroundRecipe, CanonicalSource, HEIGHT, MaterialJob, MaterialRecipe,
    Progress, StructureJob, StructureRecipe, TransportedSource, WIDTH, sha256,
};
use serde_json::{Value, json};
use std::{fs, num::NonZeroU16, path::Path, time::Instant};

const SEEDS: [u32; 6] = [0, 1, u32::MAX, 104729, 130363, 155921];
const HUES: [u16; 3] = [0, 14564, 27307];
const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/test-data/background/source-flow-fixed-v1/vectors.json"
);

fn nz(rows: u16) -> NonZeroU16 {
    NonZeroU16::new(rows).unwrap()
}

fn row_slices(rgba: &[u8]) -> Value {
    let rows: Vec<Value> =
        [(0, 0, 32), (330, 840, 96), (512, 768, 96), (1023, 1504, 32)]
            .into_iter()
            .map(|(y, x, pixels)| {
                let offset = (y * WIDTH + x) * 4;
                let bytes = &rgba[offset..offset + pixels * 4];
                let hex: String =
                    bytes.iter().map(|b| format!("{b:02x}")).collect();
                json!({"x":x,"y":y,"pixels":pixels,"rgba_hex":hex})
            })
            .collect();
    json!(rows)
}

fn structure(seed: u32, rows: u16) -> (TransportedSource, Value) {
    let start = Instant::now();
    let mut job = StructureJob::new(
        &StructureRecipe::new(seed),
        CanonicalSource::bundled(),
    )
    .unwrap();
    let payload = job.payload_bytes();
    assert!(payload <= 32 * 1024 * 1024);
    let mut calls = 0;
    let mut maximum_advance_us = 0;
    let mut previous_rows = 0;
    loop {
        let advance_start = Instant::now();
        let progress = job.advance(nz(rows)).unwrap();
        maximum_advance_us =
            maximum_advance_us.max(advance_start.elapsed().as_micros());
        calls += 1;
        match progress {
            Progress::Complete => break,
            Progress::Pending {
                completed_rows,
                total_rows,
                ..
            } => {
                assert!(completed_rows > previous_rows);
                assert!(completed_rows - previous_rows <= usize::from(rows));
                assert_eq!(total_rows, 47680);
                previous_rows = completed_rows;
            }
        }
    }
    assert_eq!(calls, 47680usize.div_ceil(usize::from(rows)));
    assert_eq!(job.advance(nz(rows)).unwrap(), Progress::Complete);
    let output = job.finish().unwrap();
    let metrics = json!({
        "structure_milliseconds":start.elapsed().as_millis(),
        "row_budget":rows,"calls":calls,
        "maximum_advance_microseconds":maximum_advance_us,
        "payload_bytes_including_source_and_tables":payload,
    });
    (output, metrics)
}

fn case(seed: u32, rows: u16, evidence: Option<&Path>) -> (Value, Value) {
    let (raw, structure_metrics) = structure(seed, rows);
    if let Some(root) = evidence {
        fs::write(root.join("transported.rgba"), raw.rgba()).unwrap();
    }
    let mut materials = Vec::new();
    let mut material_metrics = Vec::new();
    for hue in HUES {
        let recipe = MaterialRecipe::new(hue);
        let start = Instant::now();
        let mut job = MaterialJob::new(&raw, &recipe).unwrap();
        let payload = job.payload_bytes();
        assert!(payload <= 32 * 1024 * 1024);
        let mut maximum_advance_us = 0;
        let mut calls = 0;
        loop {
            let advance_start = Instant::now();
            let progress = job.advance(nz(rows)).unwrap();
            maximum_advance_us =
                maximum_advance_us.max(advance_start.elapsed().as_micros());
            calls += 1;
            if progress == Progress::Complete {
                break;
            }
        }
        assert_eq!(calls, HEIGHT.div_ceil(usize::from(rows)));
        assert_eq!(job.advance(nz(rows)).unwrap(), Progress::Complete);
        let output = job.finish().unwrap();
        material_metrics.push(json!({"hue_turn_u16":hue,
            "milliseconds":start.elapsed().as_millis(),
            "maximum_advance_microseconds":maximum_advance_us,
            "payload_bytes_including_source_and_tables":payload}));
        if let Some(root) = evidence {
            fs::write(
                root.join(format!("hue-{hue}-normal.rgba")),
                output.normal_rgba(),
            )
            .unwrap();
            fs::write(
                root.join(format!("hue-{hue}-reduced.rgba")),
                output.reduced_rgba(),
            )
            .unwrap();
        }
        assert_eq!(sha256(output.normal_rgba()), output.normal_sha256());
        assert_eq!(sha256(output.reduced_rgba()), output.reduced_sha256());
        materials.push(json!({"recipe":recipe,
            "identity_sha256":recipe.identity_sha256().unwrap(),
            "normal_sha256":output.normal_sha256(),
            "reduced_sha256":output.reduced_sha256(),
            "normal_rows":row_slices(output.normal_rgba()),
            "reduced_rows":row_slices(output.reduced_rgba())}));
    }
    assert_eq!(sha256(raw.rgba()), raw.sha256());
    if rows == 1 {
        let restored = TransportedSource::restore(
            raw.recipe().clone(),
            raw.rgba().to_vec(),
            raw.sha256(),
        )
        .unwrap();
        assert_eq!(restored.sha256(), raw.sha256());
        assert!(
            TransportedSource::restore(
                raw.recipe().clone(),
                raw.rgba().to_vec(),
                &"0".repeat(64)
            )
            .is_err()
        );
        assert!(
            MaterialJob::new(&restored, &MaterialRecipe::new(0))
                .unwrap()
                .finish()
                .is_err()
        );
    }
    let vector = json!({"recipe":raw.recipe(),
        "identity_sha256":raw.recipe().identity_sha256().unwrap(),
        "transported_sha256":raw.sha256(),
        "transported_rows":row_slices(raw.rgba()),
        "checkpoints":raw.checkpoints(),"materials":materials});
    (
        vector,
        json!({"seed":format!("{seed:08x}"),
        "structure":structure_metrics,"material":material_metrics}),
    )
}

#[test]
fn assets_and_recipe_identity_are_validated() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets/background/source-flow-fixed-v1");
    let manifest: Value =
        serde_json::from_slice(&fs::read(root.join("manifest.json")).unwrap())
            .unwrap();
    for (name, expected) in manifest["files"].as_object().unwrap() {
        let bytes = fs::read(root.join(name)).unwrap();
        assert_eq!(bytes.len() as u64, expected["bytes"].as_u64().unwrap());
        assert_eq!(sha256(&bytes), expected["sha256"].as_str().unwrap());
    }
    let recipe = BackgroundRecipe::new(104729, 14564);
    let reordered = json!({"material":{"hue_turn_u16":14564,"algorithm":recipe.material.algorithm},
        "structure":{"source_rgba_sha256":recipe.structure.source_rgba_sha256,
            "seed":"00019919","algorithm":recipe.structure.algorithm},"schema":1});
    let parsed: BackgroundRecipe = serde_json::from_str(
        &serde_json::to_string_pretty(&reordered).unwrap(),
    )
    .unwrap();
    assert_eq!(
        recipe.identity_sha256().unwrap(),
        parsed.identity_sha256().unwrap()
    );
    assert_eq!(
        recipe.canonical_json().unwrap(),
        parsed.canonical_json().unwrap()
    );
    let blue = BackgroundRecipe::new(104729, 0);
    assert_eq!(
        recipe.structure.identity_sha256().unwrap(),
        blue.structure.identity_sha256().unwrap()
    );
    assert_ne!(
        recipe.identity_sha256().unwrap(),
        blue.identity_sha256().unwrap()
    );
    assert_ne!(
        recipe.material.identity_sha256().unwrap(),
        blue.material.identity_sha256().unwrap()
    );
    for seed in ["0001991A", "19919", "0001991g", "000199190"] {
        let mut invalid = recipe.structure.clone();
        invalid.seed = seed.into();
        assert!(
            StructureJob::new(&invalid, CanonicalSource::bundled()).is_err()
        );
    }
    let mut invalid = recipe.clone();
    invalid.schema = 2;
    assert!(invalid.validate().is_err());
    invalid = recipe.clone();
    invalid.structure.algorithm.push('x');
    assert!(invalid.validate().is_err());
    invalid = recipe.clone();
    invalid.structure.source_rgba_sha256.replace_range(..1, "0");
    assert!(invalid.validate().is_err());
    invalid = recipe.clone();
    invalid.material.algorithm.push('x');
    assert!(invalid.validate().is_err());
    let mut unknown = serde_json::to_value(&recipe).unwrap();
    unknown["viewport"] = json!(1536);
    assert!(serde_json::from_value::<BackgroundRecipe>(unknown).is_err());
    assert!(format!("{:?}", CanonicalSource::bundled()).len() < 1000);
    for hue in [json!(-1), json!(65536), json!(0.5), json!("0")] {
        let mut invalid = serde_json::to_value(&recipe).unwrap();
        invalid["material"]["hue_turn_u16"] = hue;
        assert!(serde_json::from_value::<BackgroundRecipe>(invalid).is_err());
    }
    assert!(CanonicalSource::from_rgba(vec![0; 4]).is_err());
    let mut changed = CanonicalSource::bundled().rgba().to_vec();
    changed[0] ^= 1;
    assert!(CanonicalSource::from_rgba(changed).is_err());
    assert!(
        CanonicalSource::from_rgba(CanonicalSource::bundled().rgba().to_vec())
            .is_ok()
    );
    assert!(
        StructureJob::new(&recipe.structure, CanonicalSource::bundled())
            .unwrap()
            .finish()
            .is_err()
    );
}

#[test]
fn decoded_vectors_repeat_and_ignore_chunk_size() {
    let document: Value =
        serde_json::from_slice(&fs::read(FIXTURES).unwrap()).unwrap();
    let expected = document["cases"].as_array().unwrap();
    assert_eq!(expected.len(), SEEDS.len());
    for (seed, vector) in SEEDS.into_iter().zip(expected) {
        assert_eq!(&case(seed, 144, None).0, vector, "seed {seed}");
    }
    // Full repeat with a different scheduler budget, including hue variants.
    let expected = &expected[3];
    let (repeated, metrics) = case(104729, 1, None);
    assert_eq!(&repeated, expected);
    println!("chunk-one metrics: {metrics}");
    if let Ok(root) = std::env::var("FERREX_BACKGROUND_EVIDENCE_DIR") {
        fs::write(
            Path::new(&root).join("chunk-one-measurement.json"),
            serde_json::to_vec_pretty(&metrics).unwrap(),
        )
        .unwrap();
    }
}

/// Explicit fixture/evidence authoring; normal test runs never rewrite goldens.
#[test]
#[ignore]
fn write_background_vectors() {
    let evidence = std::env::var("FERREX_BACKGROUND_EVIDENCE_DIR")
        .expect("explicit evidence directory required");
    let root = Path::new(&evidence);
    assert!(root.is_absolute());
    fs::create_dir_all(root).unwrap();
    let mut cases = Vec::new();
    let mut measurements = Vec::new();
    for seed in SEEDS {
        let (vector, metrics) =
            case(seed, 144, (seed == 104729).then_some(root));
        println!("{metrics}");
        cases.push(vector);
        measurements.push(metrics);
    }
    let document = json!({"schema":1,"encoding":"decoded opaque RGBA8; interleaved i64LE flow checkpoints",
        "canonical_source_sha256":sha256(CanonicalSource::bundled().rgba()),
        "cases":cases});
    fs::write(FIXTURES, serde_json::to_vec_pretty(&document).unwrap()).unwrap();
    fs::write(
        root.join("measurements.json"),
        serde_json::to_vec_pretty(&measurements).unwrap(),
    )
    .unwrap();
}

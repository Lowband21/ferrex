use super::{
    CanonicalSource, FlowCheckpoint, GenerateError, HEIGHT, Progress,
    RGBA_BYTES, Result, Stage, StructureRecipe, TransportedSource, WIDTH,
    allocate,
    tables::{Q, add, exp, lerp, md, qd, qm, rd, sub, taper},
};
use sha2::{Digest, Sha256};
use std::num::NonZeroU16;

const W: usize = 256;
const H: usize = 144;
const N: usize = W * H;
const TOTAL_ROWS: usize = H + 20 * 16 * H + 3 * H + HEIGHT;
const TABLE_BYTES: usize = 288772;

#[derive(Debug, Clone, Copy, Default)]
struct Vortex {
    x: i64,
    y: i64,
    strength: i64,
    radius: i64,
}

#[derive(Debug)]
struct Flow {
    u: Vec<i64>,
    v: Vec<i64>,
    nu: Vec<i64>,
    nv: Vec<i64>,
    div: Vec<i64>,
    p: Vec<i64>,
    np: Vec<i64>,
    dx: Vec<i64>,
    dy: Vec<i64>,
    ndx: Vec<i64>,
    ndy: Vec<i64>,
}

impl Flow {
    fn new() -> Result<Self> {
        Ok(Self {
            u: allocate(N)?,
            v: allocate(N)?,
            nu: allocate(N)?,
            nv: allocate(N)?,
            div: allocate(N)?,
            p: allocate(N)?,
            np: allocate(N)?,
            dx: allocate(N)?,
            dy: allocate(N)?,
            ndx: allocate(N)?,
            ndy: allocate(N)?,
        })
    }

    fn payload_bytes(&self) -> usize {
        [
            &self.u, &self.v, &self.nu, &self.nv, &self.div, &self.p, &self.np,
            &self.dx, &self.dy, &self.ndx, &self.ndy,
        ]
        .iter()
        .map(|plane| plane.capacity() * size_of::<i64>())
        .sum()
    }

    fn values(&self, i: usize) -> [i64; 4] {
        [self.u[i], self.v[i], self.dx[i], self.dy[i]]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Initialize,
    AdvectVelocity,
    Divergence,
    Pressure,
    Project,
    Displacement,
    Checkpoint,
    Transport,
    Complete,
}

/// Row-bounded fluid solve and one full-resolution source transport.
pub struct StructureJob {
    recipe: StructureRecipe,
    source: CanonicalSource,
    vortices: [Vortex; 15],
    flow: Flow,
    phase: Phase,
    row: usize,
    step: usize,
    pressure_iteration: usize,
    completed_rows: usize,
    peak: i64,
    checkpoint_hash: Sha256,
    checkpoints: Vec<FlowCheckpoint>,
    rgba: Vec<u8>,
    transported_hash: Sha256,
    failed: bool,
}

impl std::fmt::Debug for StructureJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StructureJob")
            .field("recipe", &self.recipe)
            .field("phase", &self.phase)
            .field("row", &self.row)
            .field("step", &self.step)
            .field("completed_rows", &self.completed_rows)
            .field("failed", &self.failed)
            .finish()
    }
}

impl StructureJob {
    pub fn new(
        recipe: &StructureRecipe,
        source: CanonicalSource,
    ) -> Result<Self> {
        recipe.validate()?;
        let mut seed = recipe.seed_value()?;
        let mut random = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            i64::from(seed >> 16)
        };
        let mut vortices = [Vortex::default(); 15];
        for vortex in &mut vortices {
            *vortex = Vortex {
                x: random() * W as i64,
                y: random() * H as i64,
                strength: md(random() - Q / 2, 17, 10)?,
                radius: 16 * Q + 40 * random(),
            };
        }
        let mut checkpoints = Vec::new();
        checkpoints
            .try_reserve_exact(3)
            .map_err(|_| GenerateError::Allocation)?;
        Ok(Self {
            recipe: recipe.clone(),
            source,
            vortices,
            flow: Flow::new()?,
            phase: Phase::Initialize,
            row: 0,
            step: 0,
            pressure_iteration: 0,
            completed_rows: 0,
            peak: 7,
            checkpoint_hash: Sha256::new(),
            checkpoints,
            rgba: allocate(RGBA_BYTES)?,
            transported_hash: Sha256::new(),
            failed: false,
        })
    }

    pub fn advance(&mut self, max_rows: NonZeroU16) -> Result<Progress> {
        if self.failed {
            return Err(GenerateError::InvalidState);
        }
        for _ in 0..max_rows.get() {
            if self.phase == Phase::Complete {
                break;
            }
            if let Err(error) = self.advance_row() {
                self.failed = true;
                return Err(error);
            }
            self.completed_rows += 1;
        }
        Ok(self.progress())
    }

    pub fn finish(self) -> Result<TransportedSource> {
        if self.failed || self.phase != Phase::Complete {
            return Err(GenerateError::InvalidState);
        }
        Ok(TransportedSource {
            recipe: self.recipe,
            rgba: self.rgba,
            sha256: format!("{:x}", self.transported_hash.finalize()),
            checkpoints: self.checkpoints,
        })
    }

    /// Buffer capacity ledger including borrowed source and frozen tables.
    /// Excludes allocator headers, code, stack and caller/renderer copies.
    pub fn payload_bytes(&self) -> usize {
        self.source.rgba().len()
            + self.rgba.capacity()
            + self.flow.payload_bytes()
            + TABLE_BYTES
    }

    fn progress(&self) -> Progress {
        let stage = match self.phase {
            Phase::Initialize => Stage::Initialize,
            Phase::AdvectVelocity => Stage::AdvectVelocity,
            Phase::Divergence => Stage::Divergence,
            Phase::Pressure => Stage::Pressure,
            Phase::Project => Stage::Project,
            Phase::Displacement => Stage::Displacement,
            Phase::Checkpoint => Stage::Checkpoint,
            Phase::Transport => Stage::Transport,
            Phase::Complete => return Progress::Complete,
        };
        Progress::Pending {
            stage,
            completed_rows: self.completed_rows,
            total_rows: TOTAL_ROWS,
        }
    }

    fn advance_row(&mut self) -> Result<()> {
        let y = self.row;
        if self.phase == Phase::Transport {
            self.transport_row(y)?;
        } else {
            for x in 0..W {
                self.flow_cell(x, y)?;
            }
        }
        self.row += 1;
        let height = if self.phase == Phase::Transport {
            HEIGHT
        } else {
            H
        };
        if self.row == height {
            self.row = 0;
            self.end_pass();
        }
        Ok(())
    }

    fn flow_cell(&mut self, x: usize, y: usize) -> Result<()> {
        let i = y * W + x;
        let f = &mut self.flow;
        let xp = y * W + (x + 1) % W;
        let xm = y * W + (x + W - 1) % W;
        let yp = ((y + 1) % H) * W + x;
        let ym = ((y + H - 1) % H) * W + x;
        match self.phase {
            Phase::Initialize => {
                let mut u = 0;
                let mut v = 0;
                for vortex in self.vortices {
                    let rx = sub(x as i64 * Q, vortex.x)?;
                    let ry = sub(y as i64 * Q, vortex.y)?;
                    let distance = add(qm(rx, rx)?, qm(ry, ry)?)?;
                    let z = qd(distance, qm(vortex.radius, vortex.radius)?)?;
                    let e = exp(z)?;
                    u = sub(u, qm(qm(qm(ry, e)?, vortex.strength)?, 1638)?)?;
                    v = add(v, qm(qm(qm(rx, e)?, vortex.strength)?, 1638)?)?;
                }
                f.u[i] = u;
                f.v[i] = v;
            }
            Phase::AdvectVelocity => {
                let tx = sub(x as i64 * Q, qm(f.u[i], 16384)?)?;
                let ty = sub(y as i64 * Q, qm(f.v[i], 16384)?)?;
                f.nu[i] = qm(sample(&f.u, tx, ty)?, 65339)?;
                f.nv[i] = qm(sample(&f.v, tx, ty)?, 65339)?;
            }
            Phase::Divergence => {
                f.div[i] = rd(
                    add(sub(f.u[xp], f.u[xm])?, sub(f.v[yp], f.v[ym])?)?,
                    2,
                )?;
                f.p[i] = 0;
                f.np[i] = 0;
            }
            Phase::Pressure => {
                f.np[i] = rd(
                    sub(
                        add(add(add(f.p[xp], f.p[xm])?, f.p[yp])?, f.p[ym])?,
                        f.div[i],
                    )?,
                    4,
                )?;
            }
            Phase::Project => {
                f.u[i] = sub(f.u[i], rd(sub(f.p[xp], f.p[xm])?, 2)?)?;
                f.v[i] = sub(f.v[i], rd(sub(f.p[yp], f.p[ym])?, 2)?)?;
            }
            Phase::Displacement => {
                let ux = qm(f.u[i], 16384)?;
                let vy = qm(f.v[i], 16384)?;
                let tx = sub(x as i64 * Q, ux)?;
                let ty = sub(y as i64 * Q, vy)?;
                f.ndx[i] = add(sample(&f.dx, tx, ty)?, ux)?;
                f.ndy[i] = add(sample(&f.dy, tx, ty)?, vy)?;
            }
            Phase::Checkpoint => {
                for value in f.values(i) {
                    self.checkpoint_hash.update(value.to_le_bytes());
                }
                if self.step == 20 {
                    self.peak = self
                        .peak
                        .max(
                            f.dx[i]
                                .checked_abs()
                                .ok_or(GenerateError::ArithmeticRange)?,
                        )
                        .max(
                            f.dy[i]
                                .checked_abs()
                                .ok_or(GenerateError::ArithmeticRange)?,
                        );
                }
            }
            Phase::Transport | Phase::Complete => {
                return Err(GenerateError::InvalidState);
            }
        }
        Ok(())
    }

    fn end_pass(&mut self) {
        use std::mem::{swap, take};
        match self.phase {
            Phase::Initialize => self.phase = Phase::Checkpoint,
            Phase::AdvectVelocity => {
                swap(&mut self.flow.u, &mut self.flow.nu);
                swap(&mut self.flow.v, &mut self.flow.nv);
                self.phase = Phase::Divergence;
            }
            Phase::Divergence => {
                self.pressure_iteration = 0;
                self.phase = Phase::Pressure;
            }
            Phase::Pressure => {
                swap(&mut self.flow.p, &mut self.flow.np);
                self.pressure_iteration += 1;
                if self.pressure_iteration == 12 {
                    self.phase = Phase::Project;
                }
            }
            Phase::Project => self.phase = Phase::Displacement,
            Phase::Displacement => {
                swap(&mut self.flow.dx, &mut self.flow.ndx);
                swap(&mut self.flow.dy, &mut self.flow.ndy);
                self.step += 1;
                self.phase = if self.step == 1 || self.step == 20 {
                    Phase::Checkpoint
                } else {
                    Phase::AdvectVelocity
                };
            }
            Phase::Checkpoint => {
                self.checkpoints.push(FlowCheckpoint {
                    label: if self.step == 0 {
                        "initialized".into()
                    } else {
                        format!("step-{}", self.step)
                    },
                    sha256: format!(
                        "{:x}",
                        take(&mut self.checkpoint_hash).finalize()
                    ),
                    probes: [0, 1, 72 * W + 128, N - 1]
                        .map(|i| self.flow.values(i)),
                });
                self.phase = if self.step == 20 {
                    Phase::Transport
                } else {
                    Phase::AdvectVelocity
                };
            }
            Phase::Transport => self.phase = Phase::Complete,
            Phase::Complete => {}
        }
    }

    fn transport_row(&mut self, y: usize) -> Result<()> {
        let fy = md(y as i64, H as i64 * Q, HEIGHT as i64)?;
        for x in 0..WIDTH {
            let fx = md(x as i64, W as i64 * Q, WIDTH as i64)?;
            let t = taper(x, y)?;
            let dx = qm(
                qm(qd(sample(&self.flow.dx, fx, fy)?, self.peak)?, 16 * Q)?,
                t,
            )?;
            let dy = qm(
                qm(qd(sample(&self.flow.dy, fx, fy)?, self.peak)?, 16 * Q)?,
                t,
            )?;
            let sx = sub(x as i64 * Q, dx)?.clamp(0, (WIDTH - 1) as i64 * Q);
            let sy = sub(y as i64 * Q, dy)?.clamp(0, (HEIGHT - 1) as i64 * Q);
            let offset = (y * WIDTH + x) * 4;
            for channel in 0..3 {
                self.rgba[offset + channel] =
                    sample_source(self.source.rgba(), sx, sy, channel)?;
            }
            self.rgba[offset + 3] = 255;
        }
        self.transported_hash
            .update(&self.rgba[y * WIDTH * 4..(y + 1) * WIDTH * 4]);
        Ok(())
    }
}

fn sample(plane: &[i64], x: i64, y: i64) -> Result<i64> {
    let x = x.rem_euclid(W as i64 * Q);
    let y = y.rem_euclid(H as i64 * Q);
    let ix = (x / Q) as usize;
    let iy = (y / Q) as usize;
    let fx = x % Q;
    let fy = y % Q;
    let nx = (ix + 1) % W;
    let ny = (iy + 1) % H;
    lerp(
        lerp(plane[iy * W + ix], plane[iy * W + nx], fx)?,
        lerp(plane[ny * W + ix], plane[ny * W + nx], fx)?,
        fy,
    )
}

fn sample_source(source: &[u8], x: i64, y: i64, channel: usize) -> Result<u8> {
    let ix = (x / Q) as usize;
    let iy = (y / Q) as usize;
    let nx = (ix + 1).min(WIDTH - 1);
    let ny = (iy + 1).min(HEIGHT - 1);
    let value = |x, y| i64::from(source[(y * WIDTH + x) * 4 + channel]) * Q;
    let result = lerp(
        lerp(value(ix, iy), value(nx, iy), x % Q)?,
        lerp(value(ix, ny), value(nx, ny), x % Q)?,
        y % Q,
    )?;
    Ok(rd(result, Q)?.clamp(0, 255) as u8)
}

//! Particle effects (CPU-simulated, like Unity's Shuriken or Godot's
//! CPUParticles3D).
//!
//! [`ParticleEmitter`] ("Particle System") is the saved description:
//! emission (rate, bursts, shape), particle start values (lifetime, speed,
//! size, colour, rotation), forces (gravity, drag, constant velocity),
//! changes over the lifetime (colour and size gradients), and rendering
//! (camera-facing billboards, velocity-stretched billboards or trails;
//! texture; alpha or additive blending).
//!
//! The live particles ([`ParticleState`]) and the generated mesh entity
//! ([`ParticleMesh`]) are runtime-only and never saved. Particles simulate
//! while the game runs; the editor previews selected systems on real time
//! by adding [`PreviewParticles`]. Simulation is deterministic for a given
//! `seed` and time steps (tests rely on it).

use crate::inspect::{Category, ComponentCategory, DisplayName, InspectorRange};
use crate::{AssetFilter, AssetManifest, AssetUuid};
use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::NoFrustumCulling;
use bevy::light::NotShadowCaster;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use std::collections::VecDeque;

// ============================================================ authoring

/// A random range (uniform between `min` and `max`).
#[derive(Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Default, Clone)]
pub struct Range {
    pub min: f32,
    pub max: f32,
}

impl Default for Range {
    fn default() -> Self {
        Self { min: 1.0, max: 1.0 }
    }
}

impl Range {
    pub const fn new(min: f32, max: f32) -> Self {
        Self { min, max }
    }
    pub const fn fixed(v: f32) -> Self {
        Self { min: v, max: v }
    }
    fn sample(&self, rng: &mut Rng) -> f32 {
        self.min + (self.max - self.min) * rng.f32()
    }
}

#[derive(Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Default, Clone)]
pub enum EmitShape {
    Point,
    /// Out of a sphere's volume, moving outwards.
    Sphere {
        radius: f32,
    },
    /// Up (+Y) within a cone; `radius` = size of the base.
    Cone {
        angle_degrees: f32,
        radius: f32,
    },
    /// Anywhere in a box, moving up (+Y).
    Box {
        size: Vec3,
    },
    /// On a horizontal circle's edge, moving outwards.
    Circle {
        radius: f32,
    },
}

impl Default for EmitShape {
    fn default() -> Self {
        EmitShape::Cone {
            angle_degrees: 25.0,
            radius: 0.1,
        }
    }
}

/// `count` particles at `time` seconds into each cycle.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Default)]
#[reflect(Default, Clone)]
pub struct Burst {
    pub time: f32,
    pub count: u32,
}

#[derive(Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Default, Clone)]
pub struct ColorKey {
    /// 0 = birth, 1 = death.
    #[reflect(@InspectorRange::new(0.0, 1.0))]
    pub t: f32,
    pub color: Color,
}

impl Default for ColorKey {
    fn default() -> Self {
        Self {
            t: 0.0,
            color: Color::WHITE,
        }
    }
}

#[derive(Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Default, Clone)]
pub struct SizeKey {
    #[reflect(@InspectorRange::new(0.0, 1.0))]
    pub t: f32,
    /// Multiplier on the start size.
    pub size: f32,
}

impl Default for SizeKey {
    fn default() -> Self {
        Self { t: 0.0, size: 1.0 }
    }
}

#[derive(Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Default, Clone)]
pub enum ParticleRender {
    /// Camera-facing quads.
    Billboard,
    /// Quads stretched along the velocity (sparks, rain).
    Stretched { length_scale: f32 },
    /// A ribbon behind each particle.
    Trail { length_seconds: f32 },
}

impl Default for ParticleRender {
    fn default() -> Self {
        ParticleRender::Billboard
    }
}

/// What particles collide with.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Default)]
#[reflect(Default, Clone)]
pub enum ParticleCollision {
    #[default]
    Off,
    /// A flat ground at this world height (cheap).
    Ground { height: f32 },
    /// The scene's colliders (a physics raycast per particle per frame).
    World,
}

/// Particles that spawn when another particle dies (sparks from embers,
/// splashes from raindrops). They don't spawn sub-particles themselves.
#[derive(Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Default, Clone)]
pub struct SubEmitter {
    pub count: u32,
    pub speed: f32,
    pub lifetime: f32,
    /// Size relative to the parent particle.
    pub size_scale: f32,
    pub color: Color,
}

impl Default for SubEmitter {
    fn default() -> Self {
        Self {
            count: 4,
            speed: 2.0,
            lifetime: 0.5,
            size_scale: 0.5,
            color: Color::WHITE,
        }
    }
}

/// Texture-sheet animation: the texture is a grid of frames played over
/// each particle's lifetime (row by row).
#[derive(Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Default, Clone)]
pub struct Flipbook {
    pub columns: u32,
    pub rows: u32,
    /// How many times the animation plays during a lifetime.
    pub cycles: f32,
}

impl Default for Flipbook {
    fn default() -> Self {
        Self {
            columns: 4,
            rows: 4,
            cycles: 1.0,
        }
    }
}

#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Clone)]
pub enum ParticleBlend {
    #[default]
    Alpha,
    /// Glow: colours add up (fire, sparks, magic).
    Additive,
}

#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[reflect(Default, Clone)]
pub enum SimulationSpace {
    /// Particles stay where they were emitted when the object moves (smoke).
    #[default]
    World,
    /// Particles move with the object (a shield aura).
    Local,
}

/// A particle system.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("Effects"), @DisplayName("Particle System"))]
#[require(Transform, Visibility)]
pub struct ParticleEmitter {
    // ---- system
    /// Start when the game starts (or when spawned during play).
    #[reflect(@Category("System"))]
    pub play_on_start: bool,
    #[reflect(@Category("System"))]
    pub looping: bool,
    /// Length of one emission cycle (seconds).
    #[reflect(@Category("System"), @InspectorRange::new(0.05, 600.0))]
    pub duration: f32,
    #[reflect(@Category("System"), @InspectorRange::new(1.0, 100000.0))]
    pub max_particles: u32,
    #[reflect(@Category("System"))]
    pub space: SimulationSpace,
    /// 0 = a different random pattern every run.
    #[reflect(@Category("System"))]
    pub seed: u64,
    // ---- emission
    /// Particles per second.
    #[reflect(@Category("Emission"), @InspectorRange::new(0.0, 10000.0))]
    pub rate: f32,
    #[reflect(@Category("Emission"))]
    pub bursts: Vec<Burst>,
    #[reflect(@Category("Emission"))]
    pub shape: EmitShape,
    // ---- particles
    #[reflect(@Category("Particles"))]
    pub lifetime: Range,
    #[reflect(@Category("Particles"))]
    pub speed: Range,
    #[reflect(@Category("Particles"))]
    pub size: Range,
    /// Rotation at birth (degrees).
    #[reflect(@Category("Particles"))]
    pub rotation: Range,
    /// Spin (degrees per second).
    #[reflect(@Category("Particles"))]
    pub spin: Range,
    #[reflect(@Category("Particles"))]
    pub color: Color,
    // ---- forces
    /// Multiplier of Earth gravity (negative = rises).
    #[reflect(@Category("Forces"), @InspectorRange::new(-10.0, 10.0))]
    pub gravity: f32,
    /// Constant extra velocity (wind).
    #[reflect(@Category("Forces"))]
    pub velocity: Vec3,
    /// Slows particles down (per second).
    #[reflect(@Category("Forces"), @InspectorRange::new(0.0, 50.0))]
    pub drag: f32,
    // ---- over lifetime
    /// Colour multiplier over the lifetime.
    #[reflect(@Category("Over lifetime"))]
    pub color_over_life: Vec<ColorKey>,
    /// Size multiplier over the lifetime.
    #[reflect(@Category("Over lifetime"))]
    pub size_over_life: Vec<SizeKey>,
    // ---- rendering
    #[reflect(@Category("Rendering"))]
    pub render: ParticleRender,
    /// Particle texture (empty = a soft dot).
    #[reflect(@Category("Rendering"), @AssetFilter("Texture"))]
    pub texture: Option<AssetUuid>,
    #[reflect(@Category("Rendering"))]
    pub blend: ParticleBlend,
    /// Turbulence: a swirling, changing force (smoke, dust, magic).
    #[reflect(default, @Category("Turbulence"), @InspectorRange::new(0.0, 50.0))]
    pub noise_strength: f32,
    /// Size of the swirls (higher = smaller, busier).
    #[reflect(default, @Category("Turbulence"), @InspectorRange::new(0.01, 10.0))]
    pub noise_frequency: f32,
    #[reflect(default, @Category("Collision"))]
    pub collision: ParticleCollision,
    /// Speed kept after a bounce (0 = stop, 1 = perfect bounce).
    #[reflect(default, @Category("Collision"), @InspectorRange::new(0.0, 1.0))]
    pub bounce: f32,
    /// Remove particles when they hit something.
    #[reflect(default, @Category("Collision"))]
    pub die_on_collision: bool,
    #[reflect(default, @Category("Sub-emitter"))]
    pub on_death: Option<SubEmitter>,
    #[reflect(default, @Category("Rendering"))]
    pub flipbook: Option<Flipbook>,
    /// Lit by the scene's lights (else unlit, full brightness).
    #[reflect(default, @Category("Rendering"))]
    pub lit: bool,
    /// Soft particles: fade out over this distance (m) where they meet
    /// geometry, instead of a hard edge (0 = off). Unlit particles only.
    #[reflect(default, @Category("Rendering"), @InspectorRange::new(0.0, 10.0))]
    pub soft_distance: f32,
    /// Simulate on the GPU: up to 100 000 particles in one draw call, no CPU
    /// cost. Supports shapes, lifetime, speed, size, gravity, wind, the
    /// first/last colour and size keys and flipbooks; no bursts, drag,
    /// turbulence, collisions, sub-emitters or trails (local space only).
    #[reflect(default, @Category("System"))]
    pub gpu: bool,
}

impl Default for ParticleEmitter {
    fn default() -> Self {
        Self {
            play_on_start: true,
            looping: true,
            duration: 5.0,
            max_particles: 1000,
            space: SimulationSpace::World,
            seed: 0,
            rate: 20.0,
            bursts: Vec::new(),
            shape: EmitShape::default(),
            lifetime: Range::new(1.5, 2.5),
            speed: Range::new(1.5, 2.5),
            size: Range::new(0.15, 0.3),
            rotation: Range::new(0.0, 360.0),
            spin: Range::fixed(0.0),
            color: Color::WHITE,
            gravity: 0.0,
            velocity: Vec3::ZERO,
            drag: 0.0,
            color_over_life: vec![
                ColorKey {
                    t: 0.0,
                    color: Color::WHITE,
                },
                ColorKey {
                    t: 1.0,
                    color: Color::WHITE.with_alpha(0.0),
                },
            ],
            size_over_life: vec![SizeKey { t: 0.0, size: 1.0 }, SizeKey { t: 1.0, size: 1.0 }],
            render: ParticleRender::Billboard,
            texture: None,
            blend: ParticleBlend::Alpha,
            noise_strength: 0.0,
            noise_frequency: 1.0,
            collision: ParticleCollision::Off,
            bounce: 0.3,
            die_on_collision: false,
            on_death: None,
            flipbook: None,
            lit: false,
            soft_distance: 0.0,
            gpu: false,
        }
    }
}

/// A smooth, time-varying, roughly divergence-free force field (cheap sums
/// of sines at incommensurate frequencies): turbulence.
pub fn noise_force(p: Vec3, t: f32, frequency: f32) -> Vec3 {
    let q = p * frequency;
    Vec3::new(
        (q.y * 1.7 + t * 0.9).sin() + (q.z * 2.3 - t * 1.3).cos() * 0.6,
        (q.z * 1.9 + t * 1.1).sin() + (q.x * 2.1 + t * 0.7).cos() * 0.6,
        (q.x * 1.3 - t * 1.2).sin() + (q.y * 2.7 + t * 0.8).cos() * 0.6,
    ) * 0.6
}

/// UV rectangle (min, max) of a flipbook frame at life fraction `t`.
pub fn flipbook_uv(f: &Flipbook, t: f32) -> (Vec2, Vec2) {
    let (cols, rows) = (f.columns.max(1), f.rows.max(1));
    let frames = cols * rows;
    let frame = ((t.clamp(0.0, 0.9999) * f.cycles.max(0.0) * frames as f32) as u32) % frames;
    let (c, r) = (frame % cols, frame / cols);
    let size = Vec2::new(1.0 / cols as f32, 1.0 / rows as f32);
    let min = Vec2::new(c as f32, r as f32) * size;
    (min, min + size)
}

/// Gradient lookup (keys need not be sorted).
pub fn color_at(keys: &[ColorKey], t: f32) -> LinearRgba {
    let mut k: Vec<&ColorKey> = keys.iter().collect();
    k.sort_by(|a, b| a.t.total_cmp(&b.t));
    match k.as_slice() {
        [] => LinearRgba::WHITE,
        [only] => only.color.to_linear(),
        _ => {
            if t <= k[0].t {
                return k[0].color.to_linear();
            }
            for w in k.windows(2) {
                if t <= w[1].t {
                    let s = (t - w[0].t) / (w[1].t - w[0].t).max(1e-6);
                    return w[0].color.to_linear().mix(&w[1].color.to_linear(), s);
                }
            }
            k[k.len() - 1].color.to_linear()
        }
    }
}

pub fn size_at(keys: &[SizeKey], t: f32) -> f32 {
    let mut k: Vec<&SizeKey> = keys.iter().collect();
    k.sort_by(|a, b| a.t.total_cmp(&b.t));
    match k.as_slice() {
        [] => 1.0,
        [only] => only.size,
        _ => {
            if t <= k[0].t {
                return k[0].size;
            }
            for w in k.windows(2) {
                if t <= w[1].t {
                    let s = (t - w[0].t) / (w[1].t - w[0].t).max(1e-6);
                    return w[0].size + (w[1].size - w[0].size) * s;
                }
            }
            k[k.len() - 1].size
        }
    }
}

// ============================================================ simulation

/// Small deterministic RNG (xorshift64*).
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.max(1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }
    fn signed(&mut self) -> f32 {
        self.f32() * 2.0 - 1.0
    }
    fn unit_vec(&mut self) -> Vec3 {
        loop {
            let v = Vec3::new(self.signed(), self.signed(), self.signed());
            let l = v.length_squared();
            if l > 1e-4 && l <= 1.0 {
                return v / l.sqrt();
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct Particle {
    /// Position (world, or emitter-local in Local space).
    pub position: Vec3,
    pub velocity: Vec3,
    pub age: f32,
    pub lifetime: f32,
    pub size: f32,
    pub rotation: f32,
    pub spin: f32,
    /// Recent positions, newest first (trails).
    pub trail: VecDeque<(Vec3, f32)>,
    /// Spawned by a sub-emitter (doesn't spawn more; uses its colour).
    pub sub: Option<Color>,
}

/// Live particles of an emitter (runtime only).
#[derive(Component, Clone, Debug)]
pub struct ParticleState {
    pub particles: Vec<Particle>,
    /// Seconds since the system started.
    pub time: f32,
    emit_accum: f32,
    cycle: u32,
    bursts_done: Vec<bool>,
    rng: Rng,
    /// Still emitting (false after a non-looping system's duration).
    pub emitting: bool,
    pub running: bool,
}

impl ParticleState {
    pub fn new(seed: u64) -> Self {
        let seed = if seed == 0 {
            (std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(7))
                | 1
        } else {
            seed
        };
        Self {
            particles: Vec::new(),
            time: 0.0,
            emit_accum: 0.0,
            cycle: 0,
            bursts_done: Vec::new(),
            rng: Rng::new(seed),
            emitting: true,
            running: false,
        }
    }
    pub fn alive(&self) -> usize {
        self.particles.len()
    }
}

/// Spawn one particle (local position/direction; converted for World space).
fn spawn(e: &ParticleEmitter, st: &mut ParticleState, emitter: &GlobalTransform) {
    if st.particles.len() as u32 >= e.max_particles {
        return;
    }
    let rng = &mut st.rng;
    let (pos, dir) = match e.shape {
        EmitShape::Point => (Vec3::ZERO, rng.unit_vec()),
        EmitShape::Sphere { radius } => {
            let d = rng.unit_vec();
            (d * radius * rng.f32().cbrt(), d)
        }
        EmitShape::Cone {
            angle_degrees,
            radius,
        } => {
            let a = rng.f32() * std::f32::consts::TAU;
            let r = radius * rng.f32().sqrt();
            let base = Vec3::new(a.cos() * r, 0.0, a.sin() * r);
            let tilt = angle_degrees.to_radians().clamp(0.0, 3.1) * rng.f32().sqrt();
            let b = rng.f32() * std::f32::consts::TAU;
            let dir = Vec3::new(tilt.sin() * b.cos(), tilt.cos(), tilt.sin() * b.sin());
            (base, dir)
        }
        EmitShape::Box { size } => (
            Vec3::new(rng.signed(), rng.signed(), rng.signed()) * size * 0.5,
            Vec3::Y,
        ),
        EmitShape::Circle { radius } => {
            let a = rng.f32() * std::f32::consts::TAU;
            let d = Vec3::new(a.cos(), 0.0, a.sin());
            (d * radius, d)
        }
    };
    let speed = e.speed.sample(rng);
    let lifetime = e.lifetime.sample(rng).max(0.01);
    let size = e.size.sample(rng);
    let rotation = e.rotation.sample(rng).to_radians();
    let spin = e.spin.sample(rng).to_radians();
    let (position, velocity) = match e.space {
        SimulationSpace::Local => (pos, dir * speed),
        SimulationSpace::World => {
            let (_, rot, _) = emitter.to_scale_rotation_translation();
            (emitter.transform_point(pos), rot * dir * speed)
        }
    };
    st.particles.push(Particle {
        position,
        velocity,
        age: 0.0,
        lifetime,
        size,
        rotation,
        spin,
        trail: VecDeque::new(),
        sub: None,
    });
}

/// Advance a system by `dt` seconds.
pub fn step(e: &ParticleEmitter, st: &mut ParticleState, emitter: &GlobalTransform, dt: f32) {
    if dt <= 0.0 {
        return;
    }
    // Age, forces, motion.
    let gravity = Vec3::new(0.0, -9.81 * e.gravity, 0.0);
    let trail_len = match e.render {
        ParticleRender::Trail { length_seconds } => Some(length_seconds.max(0.0)),
        _ => None,
    };
    let time = st.time;
    let ground = match e.collision {
        ParticleCollision::Ground { height } => Some(match e.space {
            // Ground height is in world space; Local systems compare in local space.
            SimulationSpace::World => height,
            SimulationSpace::Local => height - emitter.translation().y,
        }),
        _ => None,
    };
    for p in &mut st.particles {
        p.age += dt;
        p.velocity += gravity * dt;
        if e.noise_strength > 0.0 {
            p.velocity += noise_force(p.position, time, e.noise_frequency) * e.noise_strength * dt;
        }
        if e.drag > 0.0 {
            p.velocity *= (1.0 - e.drag * dt).max(0.0);
        }
        p.position += (p.velocity + e.velocity) * dt;
        if let Some(h) = ground {
            if p.position.y < h {
                if e.die_on_collision {
                    p.age = p.lifetime;
                } else {
                    p.position.y = h;
                    if p.velocity.y < 0.0 {
                        p.velocity.y = -p.velocity.y * e.bounce.clamp(0.0, 1.0);
                        p.velocity.x *= 0.5 + 0.5 * e.bounce;
                        p.velocity.z *= 0.5 + 0.5 * e.bounce;
                    }
                }
            }
        }
        p.rotation += p.spin * dt;
        if let Some(len) = trail_len {
            p.trail.push_front((p.position, p.age));
            while p.trail.back().is_some_and(|(_, a)| p.age - a > len) || p.trail.len() > 32 {
                p.trail.pop_back();
            }
        }
    }
    // Sub-emitter: dying particles spawn sparks (capped by max_particles).
    if let Some(sub) = e.on_death {
        let dying: Vec<(Vec3, f32)> = st
            .particles
            .iter()
            .filter(|p| p.age >= p.lifetime && p.sub.is_none())
            .map(|p| (p.position, p.size))
            .collect();
        for (pos, size) in dying {
            for _ in 0..sub.count {
                if st.particles.len() as u32 >= e.max_particles {
                    break;
                }
                let dir = st.rng.unit_vec();
                st.particles.push(Particle {
                    position: pos,
                    velocity: dir * sub.speed,
                    age: 0.0,
                    lifetime: sub.lifetime.max(0.01),
                    size: size * sub.size_scale,
                    rotation: 0.0,
                    spin: 0.0,
                    trail: VecDeque::new(),
                    sub: Some(sub.color),
                });
            }
        }
    }
    st.particles.retain(|p| p.age < p.lifetime);

    // Emission.
    if !st.emitting {
        return;
    }
    let prev = st.time;
    st.time += dt;
    let duration = e.duration.max(0.05);
    if st.bursts_done.len() != e.bursts.len() {
        st.bursts_done = vec![false; e.bursts.len()];
    }
    let mut t0 = prev - st.cycle as f32 * duration;
    let mut remaining = dt;
    while remaining > 0.0 {
        let to_end = duration - t0;
        let slice = remaining.min(to_end.max(0.0));
        let t1 = t0 + slice;
        // Rate (fractional particles carry over).
        st.emit_accum += e.rate.max(0.0) * slice;
        while st.emit_accum >= 1.0 {
            st.emit_accum -= 1.0;
            spawn(e, st, emitter);
        }
        for (i, b) in e.bursts.iter().enumerate() {
            if !st.bursts_done[i] && b.time <= t1 {
                st.bursts_done[i] = true;
                for _ in 0..b.count {
                    spawn(e, st, emitter);
                }
            }
        }
        remaining -= slice;
        if t1 >= duration - 1e-6 {
            if e.looping {
                st.cycle += 1;
                st.bursts_done.iter_mut().for_each(|d| *d = false);
                t0 = 0.0;
            } else {
                st.emitting = false;
                break;
            }
        } else {
            t0 = t1;
        }
    }
}

// ============================================================ rendering

/// The generated mesh of an emitter (runtime only; despawned with it).
#[derive(Component)]
#[relationship(relationship_target = ParticleMeshes)]
pub struct ParticleMesh(pub Entity);

#[derive(Component, Default)]
#[relationship_target(relationship = ParticleMesh, linked_spawn)]
pub struct ParticleMeshes(Vec<Entity>);

impl ParticleMeshes {
    pub fn entity(&self) -> Option<Entity> {
        self.0.first().copied()
    }
}

/// Simulate this emitter in Edit mode on real time (editor preview).
#[derive(Component, Default)]
pub struct PreviewParticles;

/// Shared particle resources: the default soft-dot texture.
#[derive(Resource)]
pub struct ParticleAssets {
    pub default_texture: Handle<Image>,
}

impl FromWorld for ParticleAssets {
    fn from_world(world: &mut World) -> Self {
        let n = 64u32;
        let mut data = Vec::with_capacity((n * n * 4) as usize);
        for y in 0..n {
            for x in 0..n {
                let d = Vec2::new(
                    x as f32 + 0.5 - n as f32 / 2.0,
                    y as f32 + 0.5 - n as f32 / 2.0,
                )
                .length()
                    / (n as f32 / 2.0);
                let a = (1.0 - d).clamp(0.0, 1.0).powf(1.6);
                data.extend_from_slice(&[255, 255, 255, (a * 255.0) as u8]);
            }
        }
        let image = Image::new(
            bevy::render::render_resource::Extent3d {
                width: n,
                height: n,
                depth_or_array_layers: 1,
            },
            bevy::render::render_resource::TextureDimension::D2,
            data,
            bevy::render::render_resource::TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
        );
        let default_texture = world
            .get_resource_mut::<Assets<Image>>()
            .map(|mut a| a.add(image))
            .unwrap_or_default();
        Self { default_texture }
    }
}

/// The camera particles face: the editor's scene camera or the game camera,
/// whichever is active and highest ordered.
fn view_camera<F: bevy::ecs::query::QueryFilter>(
    cameras: &Query<(&GlobalTransform, &Camera), F>,
) -> Option<GlobalTransform> {
    cameras
        .iter()
        .filter(|(_, c)| c.is_active)
        .max_by_key(|(_, c)| c.order)
        .map(|(g, _)| *g)
}

/// Build quads (billboards / stretched) or ribbons (trails) for a system.
/// Billboards for the particle shader: each quad's four corners sit at the
/// particle's centre, with the corner's offset in the view plane (rotation
/// and size applied) in the normal; the shader turns them to face whichever
/// camera draws them (the game view and the picture-in-picture alike).
pub fn build_view_facing_mesh(
    e: &ParticleEmitter,
    st: &ParticleState,
    emitter: &GlobalTransform,
    cam: Option<&GlobalTransform>,
    mesh: &mut Mesh,
) {
    let to_world = |p: Vec3| match e.space {
        SimulationSpace::World => p,
        SimulationSpace::Local => emitter.transform_point(p),
    };
    let cam_pos = cam
        .map(|c| c.translation())
        .unwrap_or(Vec3::new(0.0, 0.0, 10.0));
    let base = e.color.to_linear();
    let n = st.particles.len();
    let (mut pos, mut nrm, mut uv, mut col, mut idx) = (
        Vec::with_capacity(n * 4),
        Vec::with_capacity(n * 4),
        Vec::with_capacity(n * 4),
        Vec::with_capacity(n * 4),
        Vec::with_capacity(n * 6),
    );
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|a, b| {
        to_world(st.particles[*b].position)
            .distance_squared(cam_pos)
            .total_cmp(&to_world(st.particles[*a].position).distance_squared(cam_pos))
    });
    for i in order {
        let p = &st.particles[i];
        let t = (p.age / p.lifetime).clamp(0.0, 1.0);
        let g = color_at(&e.color_over_life, t);
        let b = p.sub.map(|c| c.to_linear()).unwrap_or(base);
        let c = [
            g.red * b.red,
            g.green * b.green,
            g.blue * b.blue,
            g.alpha * b.alpha,
        ];
        let (uv_min, uv_max) = e
            .flipbook
            .as_ref()
            .map(|f| flipbook_uv(f, t))
            .unwrap_or((Vec2::ZERO, Vec2::ONE));
        let half = p.size * size_at(&e.size_over_life, t) * 0.5;
        let (sn, cs) = p.rotation.sin_cos();
        let center = to_world(p.position).to_array();
        let base_i = pos.len() as u32;
        for (corner, u) in [
            (Vec2::new(-1.0, -1.0), [uv_min.x, uv_max.y]),
            (Vec2::new(1.0, -1.0), [uv_max.x, uv_max.y]),
            (Vec2::new(1.0, 1.0), [uv_max.x, uv_min.y]),
            (Vec2::new(-1.0, 1.0), [uv_min.x, uv_min.y]),
        ] {
            let r = Vec2::new(corner.x * cs - corner.y * sn, corner.x * sn + corner.y * cs) * half;
            pos.push(center);
            nrm.push([r.x, r.y, 0.0]);
            uv.push(u);
            col.push(c);
        }
        idx.extend_from_slice(&[
            base_i,
            base_i + 1,
            base_i + 2,
            base_i,
            base_i + 2,
            base_i + 3,
        ]);
    }
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, nrm);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, col);
    mesh.insert_indices(Indices::U32(idx));
}

pub fn build_mesh(
    e: &ParticleEmitter,
    st: &ParticleState,
    emitter: &GlobalTransform,
    cam: Option<&GlobalTransform>,
    mesh: &mut Mesh,
) {
    let to_world = |p: Vec3| match e.space {
        SimulationSpace::World => p,
        SimulationSpace::Local => emitter.transform_point(p),
    };
    let to_world_dir = |v: Vec3| match e.space {
        SimulationSpace::World => v,
        SimulationSpace::Local => emitter.affine().transform_vector3(v),
    };
    let (cam_pos, cam_right, cam_up) = cam
        .map(|c| (c.translation(), *c.right(), *c.up()))
        .unwrap_or((Vec3::new(0.0, 0.0, 10.0), Vec3::X, Vec3::Y));
    let base = e.color.to_linear();
    let mut pos: Vec<[f32; 3]> = Vec::new();
    let mut uv: Vec<[f32; 2]> = Vec::new();
    let mut col: Vec<[f32; 4]> = Vec::new();
    let mut idx: Vec<u32> = Vec::new();
    // Back to front, for alpha blending.
    let mut order: Vec<usize> = (0..st.particles.len()).collect();
    order.sort_by(|a, b| {
        let da = to_world(st.particles[*a].position).distance_squared(cam_pos);
        let db = to_world(st.particles[*b].position).distance_squared(cam_pos);
        db.total_cmp(&da)
    });
    for i in order {
        let p = &st.particles[i];
        let t = (p.age / p.lifetime).clamp(0.0, 1.0);
        let g = color_at(&e.color_over_life, t);
        let base = p.sub.map(|c| c.to_linear()).unwrap_or(base);
        let c = [
            g.red * base.red,
            g.green * base.green,
            g.blue * base.blue,
            g.alpha * base.alpha,
        ];
        let (uv_min, uv_max) = e
            .flipbook
            .as_ref()
            .map(|f| flipbook_uv(f, t))
            .unwrap_or((Vec2::ZERO, Vec2::ONE));
        let half = p.size * size_at(&e.size_over_life, t) * 0.5;
        let center = to_world(p.position);
        match e.render {
            ParticleRender::Billboard | ParticleRender::Stretched { .. } => {
                let (right, up) = match e.render {
                    ParticleRender::Stretched { length_scale } => {
                        let v = to_world_dir(p.velocity);
                        let view = (center - cam_pos).normalize_or_zero();
                        let along = v.normalize_or(cam_up);
                        let side = along.cross(view).normalize_or(cam_right);
                        (
                            side * half,
                            along * (half + v.length() * length_scale.max(0.0) * 0.5),
                        )
                    }
                    _ => {
                        let (s, c) = p.rotation.sin_cos();
                        (
                            cam_right * (c * half) + cam_up * (s * half),
                            cam_up * (c * half) - cam_right * (s * half),
                        )
                    }
                };
                let base_i = pos.len() as u32;
                for (corner, u) in [
                    (-right - up, [uv_min.x, uv_max.y]),
                    (right - up, [uv_max.x, uv_max.y]),
                    (right + up, [uv_max.x, uv_min.y]),
                    (-right + up, [uv_min.x, uv_min.y]),
                ] {
                    pos.push((center + corner).to_array());
                    uv.push(u);
                    col.push(c);
                }
                idx.extend_from_slice(&[
                    base_i,
                    base_i + 1,
                    base_i + 2,
                    base_i,
                    base_i + 2,
                    base_i + 3,
                ]);
            }
            ParticleRender::Trail { .. } => {
                let points: Vec<Vec3> = std::iter::once(center)
                    .chain(p.trail.iter().skip(1).map(|(q, _)| to_world(*q)))
                    .collect();
                if points.len() < 2 {
                    continue;
                }
                let n = points.len();
                let base_i = pos.len() as u32;
                for (k, q) in points.iter().enumerate() {
                    let next = if k + 1 < n {
                        points[k + 1]
                    } else {
                        points[k - 1] * -1.0 + *q * 2.0
                    };
                    let along = (*q - next).normalize_or(cam_up);
                    let side = along
                        .cross((*q - cam_pos).normalize_or_zero())
                        .normalize_or(cam_right)
                        * half;
                    let fade = 1.0 - k as f32 / (n - 1) as f32;
                    let cc = [c[0], c[1], c[2], c[3] * fade];
                    let v = k as f32 / (n - 1) as f32;
                    pos.push((*q - side).to_array());
                    pos.push((*q + side).to_array());
                    uv.push([0.0, v]);
                    uv.push([1.0, v]);
                    col.push(cc);
                    col.push(cc);
                }
                for k in 0..(n as u32 - 1) {
                    let a = base_i + k * 2;
                    idx.extend_from_slice(&[a, a + 1, a + 3, a, a + 3, a + 2]);
                }
            }
        }
    }
    let normals = vec![[0.0, 1.0, 0.0]; pos.len()];
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, col);
    mesh.insert_indices(Indices::U32(idx));
}

fn empty_mesh() -> Mesh {
    let mut m = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    );
    m.insert_attribute(Mesh::ATTRIBUTE_POSITION, Vec::<[f32; 3]>::new());
    m.insert_indices(Indices::U32(Vec::new()));
    m
}

// ------------------------------------------------------------ particle material

/// Uniforms of the particle shader (see `shaders/particles.wesl`).
#[derive(bevy::render::render_resource::ShaderType, Clone, Copy, Debug, Default, PartialEq)]
pub struct ParticleParams {
    pub mode_soft: Vec4,
    pub life_speed: Vec4,
    pub size: Vec4,
    pub gravity_rate: Vec4,
    pub shape: Vec4,
    pub shape_box: Vec4,
    pub color_birth: Vec4,
    pub color_death: Vec4,
    pub flip: Vec4,
    pub wind: Vec4,
}

/// Unlit particles (CPU and GPU), with soft-particle fading.
#[derive(Asset, TypePath, bevy::render::render_resource::AsBindGroup, Clone, Debug)]
pub struct ParticleMaterial {
    #[uniform(0)]
    pub params: ParticleParams,
    #[texture(1)]
    #[sampler(2)]
    pub texture: Handle<Image>,
    pub additive: bool,
}

const PARTICLE_SHADER: &str = "embedded://becy_runtime/shaders/particles.wesl";

impl Material for ParticleMaterial {
    fn vertex_shader() -> bevy::shader::ShaderRef {
        PARTICLE_SHADER.into()
    }
    fn fragment_shader() -> bevy::shader::ShaderRef {
        PARTICLE_SHADER.into()
    }
    fn alpha_mode(&self) -> AlphaMode {
        if self.additive {
            AlphaMode::Add
        } else {
            AlphaMode::Blend
        }
    }
    /// Quads are seen from either side (the GPU path flips V for the image).
    fn specialize(
        _: &bevy::pbr::MaterialPipeline,
        descriptor: &mut bevy::render::render_resource::RenderPipelineDescriptor,
        _: &bevy::mesh::MeshVertexBufferLayoutRef,
        _: bevy::pbr::MaterialPipelineKey<Self>,
    ) -> Result<(), bevy::render::render_resource::SpecializedMeshPipelineError> {
        descriptor.primitive.cull_mode = None;
        Ok(())
    }
}

/// Shader uniforms for an emitter. `start` = shader time at which the system
/// started (`None` = not running: nothing shows).
pub fn particle_params(
    e: &ParticleEmitter,
    emitter: &GlobalTransform,
    start: Option<f32>,
) -> ParticleParams {
    let first_c = e
        .color_over_life
        .iter()
        .min_by(|a, b| a.t.total_cmp(&b.t))
        .map(|k| k.color.to_linear())
        .unwrap_or(LinearRgba::WHITE);
    let last_c = e
        .color_over_life
        .iter()
        .max_by(|a, b| a.t.total_cmp(&b.t))
        .map(|k| k.color.to_linear())
        .unwrap_or(LinearRgba::WHITE);
    let base = e.color.to_linear();
    let mul = |a: LinearRgba, b: LinearRgba| {
        Vec4::new(
            a.red * b.red,
            a.green * b.green,
            a.blue * b.blue,
            a.alpha * b.alpha,
        )
    };
    let first_s = e
        .size_over_life
        .iter()
        .min_by(|a, b| a.t.total_cmp(&b.t))
        .map(|k| k.size)
        .unwrap_or(1.0);
    let last_s = e
        .size_over_life
        .iter()
        .max_by(|a, b| a.t.total_cmp(&b.t))
        .map(|k| k.size)
        .unwrap_or(1.0);
    // World gravity and wind in the emitter's space (GPU particles live there).
    let inv = emitter.affine().inverse();
    let gravity = inv.transform_vector3(Vec3::new(0.0, -9.81 * e.gravity, 0.0));
    let wind = inv.transform_vector3(e.velocity);
    let (kind, radius, angle, bx) = match e.shape {
        EmitShape::Point => (0.0, 0.0, 0.0, Vec3::ZERO),
        EmitShape::Sphere { radius } => (1.0, radius, 0.0, Vec3::ZERO),
        EmitShape::Cone {
            angle_degrees,
            radius,
        } => (2.0, radius, angle_degrees.to_radians(), Vec3::ZERO),
        EmitShape::Box { size } => (3.0, 0.0, 0.0, size),
        EmitShape::Circle { radius } => (4.0, radius, 0.0, Vec3::ZERO),
    };
    let flip = e
        .flipbook
        .map(|f| Vec4::new(f.columns as f32, f.rows as f32, f.cycles, 1.0))
        .unwrap_or(Vec4::ZERO);
    ParticleParams {
        mode_soft: Vec4::new(
            if e.gpu { 1.0 } else { 0.0 },
            e.soft_distance.max(0.0),
            start.unwrap_or(1.0e9),
            e.max_particles.max(1) as f32,
        ),
        life_speed: Vec4::new(
            e.lifetime.min,
            e.lifetime.max.max(e.lifetime.min),
            e.speed.min,
            e.speed.max.max(e.speed.min),
        ),
        size: Vec4::new(e.size.min, e.size.max.max(e.size.min), first_s, last_s),
        gravity_rate: gravity.extend(e.rate.max(0.0)),
        shape: Vec4::new(kind, radius, angle, 0.0),
        shape_box: bx.extend(0.0),
        color_birth: mul(base, first_c),
        color_death: mul(base, last_c),
        flip,
        wind: wind.extend(if e.looping { 0.0 } else { e.duration }),
    }
}

/// One quad per particle slot for the GPU path (slot index in the colour's red).
pub fn gpu_particle_mesh(slots: u32) -> Mesh {
    let n = slots.max(1) as usize;
    let mut pos = Vec::with_capacity(n * 4);
    let mut uv = Vec::with_capacity(n * 4);
    let mut col = Vec::with_capacity(n * 4);
    let mut idx = Vec::with_capacity(n * 6);
    for i in 0..n {
        for c in [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]] {
            pos.push([0.0f32, 0.0, 0.0]);
            uv.push(c);
            col.push([i as f32, 0.0, 0.0, 1.0]);
        }
        let b = (i * 4) as u32;
        idx.extend_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
    }
    // (Kept in the main world too: tools that inspect meshes must not panic.)
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, pos)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0f32, 0.0, 1.0]; n * 4])
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uv)
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, col)
    .with_inserted_indices(Indices::U32(idx))
}

fn material_for(e: &ParticleEmitter, texture: Handle<Image>) -> StandardMaterial {
    StandardMaterial {
        base_color_texture: Some(texture),
        unlit: !e.lit,
        double_sided: true,
        cull_mode: None,
        alpha_mode: match e.blend {
            ParticleBlend::Alpha => AlphaMode::Blend,
            ParticleBlend::Additive => AlphaMode::Add,
        },
        fog_enabled: true,
        ..default()
    }
}

// ============================================================ systems

/// Create state and render entities; restart when the description changes.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn setup_emitters(
    mut commands: Commands,
    emitters: Query<
        (
            Entity,
            Ref<ParticleEmitter>,
            &GlobalTransform,
            Option<&ParticleMeshes>,
            Has<ParticleState>,
        ),
        Or<(Changed<ParticleEmitter>, Without<ParticleState>)>,
    >,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut particle_materials: Option<ResMut<Assets<ParticleMaterial>>>,
    std_mats: Query<&MeshMaterial3d<StandardMaterial>>,
    particle_mats: Query<&MeshMaterial3d<ParticleMaterial>>,
    mesh_handles: Query<&Mesh3d>,
    assets: Res<ParticleAssets>,
    manifest: Res<AssetManifest>,
    server: Res<AssetServer>,
) {
    for (e, em, gt, mesh_link, has_state) in &emitters {
        let texture = em
            .texture
            .and_then(|id| manifest.path(id))
            .map(|p| server.load(p.to_string()))
            .unwrap_or_else(|| assets.default_texture.clone());
        // Lit particles use the PBR material; the rest (and every GPU system)
        // the particle shader. Headless apps (no renderer) fall back to PBR.
        let custom = particle_materials.is_some() && (!em.lit || em.gpu);
        let mesh = if em.gpu {
            gpu_particle_mesh(em.max_particles.min(100_000))
        } else {
            empty_mesh()
        };
        let target = match mesh_link.and_then(|m| m.entity()) {
            Some(m) => m,
            None => commands
                .spawn((
                    Name::new("Particles"),
                    ParticleMesh(e),
                    Mesh3d(meshes.add(empty_mesh())),
                    Transform::default(),
                    Visibility::default(),
                    NoFrustumCulling,
                    NotShadowCaster,
                ))
                .id(),
        };
        // GPU systems draw in the emitter's space: parent the mesh entity's
        // transform to the emitter each frame (see `render`); CPU meshes are world space.
        if em.gpu || em.is_changed() {
            match mesh_handles.get(target) {
                Ok(h) if mesh_link.is_some() => {
                    let _ = meshes.insert(h.0.id(), mesh);
                }
                _ => {
                    commands.entity(target).insert(Mesh3d(meshes.add(mesh)));
                }
            }
        }
        if custom {
            let mat = ParticleMaterial {
                params: particle_params(&em, gt, None),
                texture,
                additive: em.blend == ParticleBlend::Additive,
            };
            let pm = particle_materials.as_mut().unwrap();
            match particle_mats.get(target) {
                Ok(h) => {
                    let _ = pm.insert(h.0.id(), mat);
                }
                Err(_) => {
                    commands
                        .entity(target)
                        .remove::<MeshMaterial3d<StandardMaterial>>()
                        .insert(MeshMaterial3d(pm.add(mat)));
                }
            }
        } else {
            let material = material_for(&em, texture);
            let existing = std_mats
                .get(target)
                .ok()
                .map(|h| h.0.id())
                .filter(|id| materials.contains(*id));
            match existing {
                Some(id) => {
                    let _ = materials.insert(id, material);
                }
                None => {
                    commands
                        .entity(target)
                        .remove::<MeshMaterial3d<ParticleMaterial>>()
                        .insert(MeshMaterial3d(materials.add(material)));
                }
            }
        }
        // A changed description restarts the system (immediate feedback while tuning).
        if !has_state || em.is_changed() {
            commands.entity(e).insert(ParticleState::new(em.seed));
        }
    }
}

/// Soft particles need the camera's depth prepass.
#[allow(clippy::type_complexity)]
fn depth_prepass_for_soft_particles(
    mut commands: Commands,
    emitters: Query<&ParticleEmitter>,
    cameras: Query<
        Entity,
        (
            With<Camera3d>,
            Without<bevy::core_pipeline::prepass::DepthPrepass>,
            Or<(With<crate::GameCamera>, With<crate::EnvironmentTarget>)>,
        ),
    >,
) {
    if cameras.is_empty()
        || !emitters
            .iter()
            .any(|e| e.soft_distance > 0.0 && (!e.lit || e.gpu))
    {
        return;
    }
    for c in &cameras {
        commands
            .entity(c)
            .insert(bevy::core_pipeline::prepass::DepthPrepass);
    }
}

/// Advance systems: game time while playing; real time for editor previews.
#[allow(clippy::too_many_arguments)]
fn simulate(
    mut emitters: Query<(
        Entity,
        &ParticleEmitter,
        &mut ParticleState,
        &GlobalTransform,
        Has<PreviewParticles>,
    )>,
    spatial: Option<avian3d::prelude::SpatialQuery>,
    time: Res<Time>,
    real: Res<Time<Real>>,
    state: Res<State<crate::PlayState>>,
    next: Res<NextState<crate::PlayState>>,
    step_req: Res<crate::StepRequest>,
) {
    let running = crate::gameplay_should_run(state, next, step_req);
    for (entity, em, mut st, gt, preview) in &mut emitters {
        let dt = if running {
            if !st.running {
                // Game start: begin fresh (a preview may have left particles).
                if !em.play_on_start {
                    continue;
                }
                *st = ParticleState::new(em.seed);
                st.running = true;
            }
            time.delta_secs()
        } else if preview {
            real.delta_secs().min(0.1)
        } else {
            continue;
        };
        if em.gpu {
            // Simulated in the shader: only the clock advances.
            st.time += dt;
            st.running = st.running || running;
            continue;
        }
        let before: Vec<Vec3> = if em.collision == ParticleCollision::World {
            st.particles.iter().map(|p| p.position).collect()
        } else {
            Vec::new()
        };
        step(em, &mut st, gt, dt);
        if let (ParticleCollision::World, Some(q)) = (em.collision, spatial.as_ref()) {
            collide_world(em, &mut st, gt, &before, q, entity);
        }
    }
}

/// Scene collisions: a ray along each particle's movement this frame.
fn collide_world(
    e: &ParticleEmitter,
    st: &mut ParticleState,
    emitter: &GlobalTransform,
    before: &[Vec3],
    q: &avian3d::prelude::SpatialQuery,
    me: Entity,
) {
    let filter = avian3d::prelude::SpatialQueryFilter::from_excluded_entities([me]);
    let to_world = |p: Vec3| {
        if e.space == SimulationSpace::Local {
            emitter.transform_point(p)
        } else {
            p
        }
    };
    let inv = emitter.affine().inverse();
    for (p, from) in st.particles.iter_mut().zip(before.iter()) {
        let (a, b) = (to_world(*from), to_world(p.position));
        let d = b - a;
        let len = d.length();
        let Ok(dir) = Dir3::new(d) else { continue };
        if let Some(hit) = q.cast_ray(a, dir, len, true, &filter) {
            if e.die_on_collision {
                p.age = p.lifetime;
                continue;
            }
            let n = hit.normal;
            let at = a + *dir * hit.distance + n * 0.01;
            let world_v = if e.space == SimulationSpace::Local {
                emitter.affine().transform_vector3(p.velocity)
            } else {
                p.velocity
            };
            let reflected = (world_v - 2.0 * world_v.dot(n) * n) * e.bounce.clamp(0.0, 1.0);
            if e.space == SimulationSpace::Local {
                p.position = inv.transform_point3(at);
                p.velocity = inv.transform_vector3(reflected);
            } else {
                p.position = at;
                p.velocity = reflected;
            }
        }
    }
}

/// Rebuild the particle meshes facing the active camera.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn render(
    emitters: Query<(
        &ParticleEmitter,
        &ParticleState,
        &GlobalTransform,
        &ParticleMeshes,
        Has<PreviewParticles>,
    )>,
    mut mesh_entities: Query<
        (
            &Mesh3d,
            Option<&MeshMaterial3d<ParticleMaterial>>,
            &mut Transform,
            &mut GlobalTransform,
        ),
        (With<ParticleMesh>, Without<ParticleEmitter>),
    >,
    mut meshes: ResMut<Assets<Mesh>>,
    mut particle_materials: Option<ResMut<Assets<ParticleMaterial>>>,
    cameras: Query<(&GlobalTransform, &Camera), Without<ParticleMesh>>,
    time: Res<Time>,
) {
    let cam = view_camera(&cameras);
    let now = time.elapsed_secs_wrapped();
    for (em, st, gt, link, preview) in &emitters {
        let Some(m) = link.entity() else { continue };
        let Ok((mesh, pmat, mut tf, mut mgt)) = mesh_entities.get_mut(m) else {
            continue;
        };
        // The particle shader's per-frame inputs (start time, gravity in the
        // emitter's current space).
        let view_facing = pmat.is_some() && !em.gpu && em.render == ParticleRender::Billboard;
        if let (Some(h), Some(pm)) = (pmat, particle_materials.as_mut()) {
            let start = (st.running || preview).then(|| now - st.time);
            let mut params = particle_params(em, gt, start);
            if view_facing {
                params.mode_soft.x = 2.0;
            }
            if pm.get(&h.0).is_some_and(|m| m.params != params) {
                if let Some(mut mat) = pm.get_mut(&h.0) {
                    mat.params = params;
                }
            }
        }
        if em.gpu {
            // The quads are positioned in the emitter's space by the shader.
            let want = gt.compute_transform();
            if *tf != want {
                *tf = want;
                *mgt = *gt;
            }
            continue;
        }
        if *tf != Transform::IDENTITY {
            *tf = Transform::IDENTITY;
            *mgt = GlobalTransform::IDENTITY;
        }
        // Nothing alive and already empty: don't touch the asset (a rewrite
        // re-uploads it, and Bevy warns about every empty mesh upload).
        if st.particles.is_empty()
            && meshes
                .get(&mesh.0)
                .is_some_and(|mesh| mesh.count_vertices() == 0)
        {
            continue;
        }
        if let Some(mut m) = meshes.get_mut(&mesh.0) {
            if view_facing {
                build_view_facing_mesh(em, st, gt, cam.as_ref(), &mut m);
            } else {
                build_mesh(em, st, gt, cam.as_ref(), &mut m);
            }
        }
    }
}

/// Restart a system now (editor ↺, or game code).
pub fn restart(world: &mut World, e: Entity) {
    let Some(seed) = world.get::<ParticleEmitter>(e).map(|em| em.seed) else {
        return;
    };
    let running = world.get::<ParticleState>(e).is_some_and(|s| s.running);
    let mut st = ParticleState::new(seed);
    st.running = running;
    world.entity_mut(e).insert(st);
}

pub(crate) fn plugin(app: &mut App) {
    app.register_type::<Range>()
        .register_type::<EmitShape>()
        .register_type::<Burst>()
        .register_type::<ColorKey>()
        .register_type::<SizeKey>()
        .register_type::<ParticleRender>()
        .register_type::<ParticleBlend>()
        .register_type::<SimulationSpace>()
        .register_type::<ParticleEmitter>()
        .register_type::<ParticleCollision>()
        .register_type::<SubEmitter>()
        .register_type::<Flipbook>()
        .init_resource::<ParticleAssets>()
        .add_systems(Update, simulate.after(crate::GameplaySet))
        .add_systems(
            PostUpdate,
            (
                setup_emitters.before(TransformSystems::Propagate),
                render.after(TransformSystems::Propagate),
                depth_prepass_for_soft_particles,
            ),
        );
    if app.is_plugin_added::<bevy::pbr::PbrPlugin>() {
        bevy::asset::embedded_asset!(app, "shaders/particles.wesl");
        app.add_plugins(MaterialPlugin::<ParticleMaterial>::default());
    }
}

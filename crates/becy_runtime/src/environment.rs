//! Scene environment: ambient light, background, fog and the camera
//! post-processing stack (tonemapping, exposure, bloom).
//!
//! [`SceneEnvironment`] is a reflected resource saved inside the scene file,
//! so a level carries its own look. It is applied to every game camera and
//! to any other camera marked [`EnvironmentTarget`] (the editor marks its
//! scene camera when "Preview environment" is on).

use crate::GameCamera;
use crate::inspect::{Category, InspectorRange, Slider};
use bevy::camera::Exposure;
use bevy::camera::Hdr;
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::pbr::{DistanceFog, FogFalloff};
use bevy::post_process::bloom::Bloom;
use bevy::prelude::*;

/// What's behind the scene.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Default)]
#[reflect(Default, Clone)]
pub enum Sky {
    /// The background colour.
    #[default]
    Color,
    /// A physically based sky from the sun's direction (the scene's
    /// directional light). Bright: raise the exposure (≈ 13) for daylight.
    Atmosphere,
}

#[derive(Reflect, Clone, Copy, Debug, PartialEq, Default)]
#[reflect(Default, Clone)]
pub enum ToneMapper {
    None,
    Reinhard,
    AcesFitted,
    AgX,
    #[default]
    TonyMcMapface,
    BlenderFilmic,
}

impl ToneMapper {
    fn to_bevy(self) -> Tonemapping {
        match self {
            ToneMapper::None => Tonemapping::None,
            ToneMapper::Reinhard => Tonemapping::Reinhard,
            ToneMapper::AcesFitted => Tonemapping::AcesFitted,
            ToneMapper::AgX => Tonemapping::AgX,
            ToneMapper::TonyMcMapface => Tonemapping::TonyMcMapface,
            ToneMapper::BlenderFilmic => Tonemapping::BlenderFilmic,
        }
    }
}

#[derive(Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Default, Clone)]
pub enum FogMode {
    /// Fog grows linearly between two distances.
    Linear { start: f32, end: f32 },
    /// Natural-looking exponential falloff.
    Exponential { density: f32 },
    /// Denser haze with a clearer near range.
    ExponentialSquared { density: f32 },
}

impl Default for FogMode {
    fn default() -> Self {
        FogMode::Linear {
            start: 15.0,
            end: 60.0,
        }
    }
}

#[derive(Reflect, Clone, Debug, PartialEq)]
#[reflect(Default, Clone)]
pub struct FogSettings {
    pub color: Color,
    pub mode: FogMode,
    /// Glow towards directional lights (sun haze). Black = off.
    pub sun_glow: Color,
}

impl Default for FogSettings {
    fn default() -> Self {
        Self {
            color: Color::srgb(0.55, 0.62, 0.7),
            mode: FogMode::default(),
            sun_glow: Color::BLACK,
        }
    }
}

/// The look of a scene: lighting environment and camera post-processing.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
#[reflect(Resource, Default, Clone)]
pub struct SceneEnvironment {
    /// Colour of indirect light that reaches everything.
    #[reflect(@Category("Lighting"))]
    pub ambient_color: Color,
    /// Strength of the ambient light (cd/m²).
    #[reflect(@Category("Lighting"), @InspectorRange::new(0.0, 2000.0))]
    pub ambient_brightness: f32,
    /// Background colour behind all geometry (Sky = Color).
    #[reflect(@Category("Lighting"))]
    pub background: Color,
    /// Colour background or a procedural atmosphere.
    #[reflect(default, @Category("Sky"))]
    pub sky: Sky,
    /// Light the scene from the sky too (reflections and ambient light from
    /// the atmosphere, i.e. image-based lighting).
    #[reflect(default, @Category("Sky"))]
    pub sky_lighting: bool,
    /// Distance fog (None = off).
    #[reflect(@Category("Fog"))]
    pub fog: Option<FogSettings>,
    /// How HDR colours are mapped to the screen.
    #[reflect(@Category("Camera"))]
    pub tonemapping: ToneMapper,
    /// Camera exposure (EV100). Higher = darker. 9.7 matches Blender.
    #[reflect(@Category("Camera"), @InspectorRange::new(-5.0, 20.0))]
    pub exposure_ev100: f32,
    /// Glow around bright pixels (0 = off). Needs bright emissive or lights.
    #[reflect(@Category("Camera"), @InspectorRange::new(0.0, 1.0), @Slider)]
    pub bloom: f32,
}

impl Default for SceneEnvironment {
    fn default() -> Self {
        Self {
            ambient_color: Color::WHITE,
            ambient_brightness: 300.0,
            background: Color::srgb(0.16, 0.17, 0.19),
            sky: Sky::Color,
            sky_lighting: false,
            fog: None,
            tonemapping: ToneMapper::TonyMcMapface,
            exposure_ev100: Exposure::EV100_BLENDER,
            bloom: 0.0,
        }
    }
}

/// The planet entity of the procedural sky (runtime only, never saved).
#[derive(Component)]
pub struct SkyAtmosphere;

/// Spawn / remove the atmosphere when the sky setting changes. Needs the
/// renderer (the scattering-medium assets); headless apps skip it.
fn apply_sky(
    mut commands: Commands,
    env: Res<SceneEnvironment>,
    existing: Query<Entity, With<SkyAtmosphere>>,
    mediums: Option<ResMut<Assets<bevy::light::atmosphere::ScatteringMedium>>>,
    mut medium: Local<Option<Handle<bevy::light::atmosphere::ScatteringMedium>>>,
) {
    if !env.is_changed() {
        return;
    }
    let want = env.sky == Sky::Atmosphere;
    match (want, existing.iter().next(), mediums) {
        (true, None, Some(mut mediums)) => {
            let handle = medium
                .get_or_insert_with(|| {
                    mediums.add(bevy::light::atmosphere::ScatteringMedium::earth(256, 256))
                })
                .clone();
            let atmosphere = bevy::light::Atmosphere::earth(handle);
            // The planet's centre is below the scene, so the ground is at y = 0.
            let below = Transform::from_translation(-Vec3::Y * atmosphere.inner_radius);
            commands.spawn((
                Name::new("Sky Atmosphere"),
                SkyAtmosphere,
                atmosphere,
                below,
            ));
        }
        (false, Some(e), _) => {
            commands.entity(e).despawn();
        }
        _ => {}
    }
}

/// Cameras that render with the scene environment (besides game cameras).
#[derive(Component, Default)]
pub struct EnvironmentTarget;

/// The Bevy fog component for these settings.
pub fn fog_component(f: &FogSettings) -> DistanceFog {
    DistanceFog {
        color: f.color,
        directional_light_color: f.sun_glow,
        directional_light_exponent: 30.0,
        falloff: match f.mode {
            FogMode::Linear { start, end } => FogFalloff::Linear { start, end },
            FogMode::Exponential { density } => FogFalloff::Exponential { density },
            FogMode::ExponentialSquared { density } => FogFalloff::ExponentialSquared { density },
        },
    }
}

/// Apply the environment to cameras (when it changes or new cameras appear).
pub(crate) fn apply_environment(
    mut commands: Commands,
    env: Res<SceneEnvironment>,
    mut ambient: ResMut<GlobalAmbientLight>,
    mut clear: ResMut<ClearColor>,
    cameras: Query<(Entity, &Camera3d), Or<(With<GameCamera>, With<EnvironmentTarget>)>>,
    new_cameras: Query<(), Or<(Added<Camera3d>, Added<EnvironmentTarget>)>>,
    mut untargeted: RemovedComponents<EnvironmentTarget>,
) {
    for e in untargeted.read() {
        if let Ok(mut ec) = commands.get_entity(e) {
            ec.remove::<(
                DistanceFog,
                Bloom,
                Hdr,
                bevy::pbr::AtmosphereSettings,
                bevy::light::AtmosphereEnvironmentMapLight,
            )>()
            .insert((Tonemapping::default(), Exposure::default()));
        }
    }
    if !env.is_changed() && new_cameras.is_empty() {
        return;
    }
    if env.is_changed() {
        ambient.color = env.ambient_color;
        ambient.brightness = env.ambient_brightness;
        clear.0 = env.background;
    }
    for (cam, cam3d) in &cameras {
        let mut ec = commands.entity(cam);
        ec.insert((
            env.tonemapping.to_bevy(),
            Exposure {
                ev100: env.exposure_ev100,
            },
        ));
        match &env.fog {
            Some(f) => {
                ec.insert(fog_component(f));
            }
            None => {
                ec.remove::<DistanceFog>();
            }
        }
        if env.bloom > 0.0 {
            ec.insert((
                Hdr,
                Bloom {
                    intensity: env.bloom,
                    ..Bloom::NATURAL
                },
            ));
        } else {
            ec.remove::<Bloom>();
        }
        if env.sky == Sky::Atmosphere {
            // The sky pass samples the depth texture. (The atmosphere itself
            // is added by `sync_atmosphere_cameras` once this is in place.)
            ec.insert(Hdr);
            use bevy::render::render_resource::TextureUsages;
            let usage = TextureUsages::from_bits_truncate(cam3d.depth_texture_usages.0);
            let want = usage | TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING;
            if usage != want {
                ec.insert(Camera3d {
                    depth_texture_usages: want.into(),
                    ..cam3d.clone()
                });
            }
        }
    }
}

/// Only *active* cameras get the atmosphere: Bevy's sky pass also runs for
/// inactive cameras, whose depth texture is stale from their last active
/// frame (and may predate the bindable usage), which the GPU rejects.
#[allow(clippy::type_complexity)]
fn sync_atmosphere_cameras(
    mut commands: Commands,
    env: Res<SceneEnvironment>,
    cameras: Query<
        (
            Entity,
            &Camera,
            &Camera3d,
            Has<bevy::pbr::AtmosphereSettings>,
            Has<bevy::light::AtmosphereEnvironmentMapLight>,
        ),
        Or<(With<GameCamera>, With<EnvironmentTarget>)>,
    >,
) {
    use bevy::render::render_resource::TextureUsages;
    for (e, cam, cam3d, has_sky, has_light) in &cameras {
        let bindable = TextureUsages::from_bits_truncate(cam3d.depth_texture_usages.0)
            .contains(TextureUsages::TEXTURE_BINDING);
        let sky = env.sky == Sky::Atmosphere && cam.is_active && bindable;
        let light = sky && env.sky_lighting;
        if sky != has_sky || light != has_light {
            let mut ec = commands.entity(e);
            if sky {
                ec.insert(bevy::pbr::AtmosphereSettings::default());
            } else {
                ec.remove::<bevy::pbr::AtmosphereSettings>();
            }
            if light {
                ec.insert(bevy::light::AtmosphereEnvironmentMapLight::default());
            } else {
                ec.remove::<bevy::light::AtmosphereEnvironmentMapLight>();
            }
        }
    }
}

pub(crate) fn plugin(app: &mut App) {
    app.register_type::<SceneEnvironment>()
        .register_type::<FogSettings>()
        .register_type::<FogMode>()
        .register_type::<ToneMapper>()
        .register_type::<Sky>()
        .init_resource::<SceneEnvironment>()
        .init_resource::<ClearColor>()
        .init_resource::<GlobalAmbientLight>()
        .add_systems(
            PostUpdate,
            (
                apply_sky,
                apply_environment,
                sync_atmosphere_cameras.after(apply_environment),
            ),
        );
}

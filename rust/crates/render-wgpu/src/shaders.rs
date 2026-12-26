//! The standard shader family (`render-shaders`) as wgpu shader modules.

pub(crate) use render_shaders::{Entry, Features, ProductShader};

mod own;

/// [`own::own`]'s modules as `build.rs` composed them, in its order.
static KEPT: &[&[u8]] = include!(concat!(env!("OUT_DIR"), "/own.rs"));

/// The module of `entry` with `features`, if the build composed it.
fn kept(entry: Entry, features: Features) -> Option<wgpu::naga::Module> {
    static OWN: std::sync::LazyLock<Vec<(Entry, Features)>> =
        std::sync::LazyLock::new(|| own::own(cfg!(not(target_arch = "wasm32"))));
    let own = OWN.iter().position(|own| *own == (entry, features))?;
    Some(render_shaders::from_kept(KEPT[own]))
}

pub(crate) struct Shaders(render_shaders::Shaders);

impl Shaders {
    pub fn new() -> Self {
        Self(render_shaders::Shaders::new())
    }

    /// The product shader a `Features::product` id names.
    pub fn product_shader(&self, product: u32) -> Option<&ProductShader> {
        self.0.product_shader(product)
    }

    /// The id a material shaded by `shader` adds to its features.
    pub fn product(&mut self, shader: ProductShader) -> u32 {
        self.0.product(shader)
    }

    /// An entry shader compiled with `features`. Only a product shader can
    /// fail to compose; the error names its file and line.
    pub fn module(
        &mut self,
        device: &wgpu::Device,
        entry: Entry,
        features: Features,
    ) -> Result<wgpu::ShaderModule, String> {
        let early = (features.contains(Features::VOLUME)
            || features.contains(Features::IMPOSTOR_DEPTH))
            && (device.features()).contains(wgpu::Features::SHADER_EARLY_DEPTH_TEST);
        let features = features.with(Features::EARLY_DEPTH, early);
        let module = match kept(entry, features) {
            Some(module) => module,
            None => self.0.compose(entry, features)?,
        };
        let label = format!("render-wgpu {entry:?}");
        #[cfg(feature = "webgpu")]
        if device.adapter_info().backend == wgpu::Backend::BrowserWebGpu {
            return Ok(device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(&label),
                source: wgpu::ShaderSource::Wgsl(browser_wgsl(&module)?.into()),
            }));
        }
        Ok(device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(&label),
            source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(module)),
        }))
    }

    /// The same. A product shader that does not compose is compiled with the
    /// standard stages instead, and its error kept in `errors`, once.
    pub fn module_or_standard(
        &mut self,
        device: &wgpu::Device,
        entry: Entry,
        features: Features,
        errors: &mut Vec<String>,
    ) -> wgpu::ShaderModule {
        self.module(device, entry, features)
            .unwrap_or_else(|error| {
                if !errors.contains(&error) {
                    errors.push(error);
                }
                crate::pipelines::standard(self.module(device, entry, features.standard_shade()))
            })
    }
}

/// A composed module as the WGSL a browser compiles. wgpu writes it the
/// same way for a browser device; this adds the one directive the family
/// needs there. A browser refuses a derivative taken under control flow it
/// cannot prove uniform, which naga does not test and the family's shaders
/// do (an alpha cutoff's `fwidth` under the material's own branch), and
/// WGSL's `derivative_uniformity` filter is how a module says so.
#[cfg(feature = "webgpu")]
fn browser_wgsl(module: &wgpu::naga::Module) -> Result<String, String> {
    use wgpu::naga::{back::wgsl, valid};
    let info = valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::all())
        .validate(module)
        .map_err(|error| error.to_string())?;
    let text = wgsl::write_string(module, &info, wgsl::WriterFlags::empty())
        .map_err(|error| error.to_string())?;
    Ok(format!("diagnostic(off, derivative_uniformity);\n{text}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apply::{material_float, MATERIAL_UNIFORM_BYTES};
    use crate::frame::frame_float;
    use wgpu::naga::{Module, TypeInner};

    /// The floats the uniform at `group`, binding 0, spans, and the float
    /// each of its members starts at.
    fn uniform(module: &Module, group: u32) -> (u32, Vec<(&str, u32)>) {
        let bound = |variable: &wgpu::naga::GlobalVariable| {
            variable
                .binding
                .is_some_and(|binding| (binding.group, binding.binding) == (group, 0))
        };
        let (_, variable) = module
            .global_variables
            .iter()
            .find(|(_, variable)| bound(variable))
            .expect("the world pass binds the uniform");
        let TypeInner::Struct { members, span } = &module.types[variable.ty].inner else {
            panic!("the uniform is a struct");
        };
        let starts = members
            .iter()
            .map(|member| {
                (
                    member.name.as_deref().unwrap_or_default(),
                    member.offset / 4,
                )
            })
            .collect();
        (span / 4, starts)
    }

    /// A renderer starts on the modules of the build (`own::own`): one made
    /// as it starts that the list lacks costs every start milliseconds.
    #[test]
    fn a_renderer_starts_without_composing() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let renderer = crate::Renderer::new(&gpu, crate::RendererOptions::default());
        assert!(!renderer.layouts.shaders.0.composed());
    }

    /// Both uniforms are written as rows of floats, not as a Rust struct the
    /// compiler would hold to the shader's.
    #[test]
    fn the_uniforms_are_written_where_the_shaders_read_them() {
        let module = render_shaders::Shaders::new()
            .compose(Entry::World, Features::default())
            .expect("the world shader composes");

        let (span, members) = uniform(&module, 0);
        assert_eq!(span as usize, frame_float::END);
        let written = [
            ("view_proj", frame_float::VIEW_PROJ),
            ("inv_view_proj", frame_float::INV_VIEW_PROJ),
            ("camera", frame_float::CAMERA),
            ("relative_view_proj", frame_float::RELATIVE_VIEW_PROJ),
            ("counts", frame_float::COUNTS),
            ("finish", frame_float::FINISH),
            ("fog_color", frame_float::FOG_COLOR),
            ("modes", frame_float::MODES),
            ("time", frame_float::TIME),
            ("balance", frame_float::BALANCE),
            ("grading", frame_float::GRADING),
            ("sun", frame_float::SUN),
            ("sun_color", frame_float::SUN_COLOR),
            ("atmosphere", frame_float::ATMOSPHERE),
            ("haze", frame_float::HAZE),
            ("moons", frame_float::MOONS),
            ("moon_light", frame_float::MOON_LIGHT),
            ("moon_light_color", frame_float::MOON_LIGHT_COLOR),
            ("sky_light", frame_float::SKY_LIGHT),
            ("probes", frame_float::PROBES),
            ("probe_grid", frame_float::PROBE_GRID),
            ("wind", frame_float::WIND),
            ("clouds", frame_float::CLOUDS),
            ("cloud_drift", frame_float::CLOUD_DRIFT),
            ("cloud_shape", frame_float::CLOUD_SHAPE),
            ("cloud_drifted", frame_float::CLOUD_DRIFTED),
            ("weather", frame_float::WEATHER),
            ("snow_color", frame_float::SNOW_COLOR),
            ("water", frame_float::WATER),
            ("backdrop", frame_float::BACKDROP),
            ("held_turn", frame_float::HELD_TURN),
            ("sea", frame_float::SEA),
            ("volumetric_fog", frame_float::VOLUMETRIC_FOG),
            ("mist", frame_float::MIST),
            ("mist_albedo", frame_float::MIST_ALBEDO),
            ("viewport", frame_float::VIEWPORT),
            ("weather_map", frame_float::WEATHER_MAP),
            ("weather_levels", frame_float::WEATHER_LEVELS),
            ("cluster_grid", frame_float::CLUSTER_GRID),
            ("cluster_depth", frame_float::CLUSTER_DEPTH),
            ("ground_marks", frame_float::GROUND_MARKS),
            ("ground_grid", frame_float::GROUND_GRID),
            ("ground_level", frame_float::GROUND_LEVEL),
            ("eye_water", frame_float::EYE_WATER),
        ];
        assert_eq!(
            members,
            written.map(|(member, float)| (member, float as u32))
        );

        let (span, members) = uniform(&module, 1);
        assert_eq!(span as usize * 4, MATERIAL_UNIFORM_BYTES);
        let written = [
            ("roughness", material_float::ROUGHNESS),
            ("alpha_cutoff", material_float::ALPHA_CUTOFF),
            ("metalness", material_float::METALNESS),
            ("normal_scale", material_float::NORMAL_SCALE),
            ("tile", material_float::TILE),
            ("sample_rect", material_float::SAMPLE_RECT),
            ("base_uv_u", material_float::UV_TRANSFORMS),
            ("base_uv_v", material_float::UV_TRANSFORMS + 4),
            ("emissive_uv_u", material_float::UV_TRANSFORMS + 8),
            ("emissive_uv_v", material_float::UV_TRANSFORMS + 12),
            ("normal_uv_u", material_float::UV_TRANSFORMS + 16),
            ("normal_uv_v", material_float::UV_TRANSFORMS + 20),
            ("occlusion_uv_u", material_float::UV_TRANSFORMS + 24),
            ("occlusion_uv_v", material_float::UV_TRANSFORMS + 28),
            ("factors", material_float::FACTORS),
            ("tex_coords", material_float::TEX_COORDS),
            ("parameters", material_float::PARAMETERS),
            ("wind", material_float::WIND),
            ("water_shallow", material_float::WATER_SHALLOW),
            ("water_deep", material_float::WATER_DEEP),
            ("water_scroll", material_float::WATER_SCROLL),
            ("water_params", material_float::WATER_PARAMS),
            ("water_absorption", material_float::WATER_ABSORPTION),
            ("water_refraction", material_float::WATER_REFRACTION),
            ("weather", material_float::WEATHER),
            ("foliage", material_float::FOLIAGE),
            ("soft", material_float::SOFT),
        ];
        assert_eq!(
            members,
            written.map(|(member, float)| (member, float as u32))
        );
    }
}

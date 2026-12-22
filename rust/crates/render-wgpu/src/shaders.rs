//! The standard shader family (`render-shaders`) as wgpu shader modules.

pub(crate) use render_shaders::{Entry, Features, ProductShader};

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
        let module = self.0.compose(entry, features)?;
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
    use crate::frame::FRAME_UNIFORM_BYTES;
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

    /// Both uniforms are written as rows of floats, not as a Rust struct the
    /// compiler would hold to the shader's.
    #[test]
    fn the_uniforms_are_written_where_the_shaders_read_them() {
        let module = render_shaders::Shaders::new()
            .compose(Entry::World, Features::default())
            .expect("the world shader composes");

        // In the order `Renderer::frame_uniform` writes them, then the
        // cluster fields `encode_view` writes after it.
        let mut at = 0;
        let written: Vec<(&str, u32)> = [
            ("view_proj", 16),
            ("inv_view_proj", 16),
            ("camera", 4),
            ("relative_view_proj", 16),
            ("counts", 4),
            ("finish", 4),
            ("fog_color", 4),
            ("modes", 4),
            ("time", 4),
            ("balance", 4),
            ("grading", 4),
            ("sun", 4),
            ("sun_color", 4),
            ("atmosphere", 4),
            ("haze", 4),
            ("moons", render_model::MOON_SLOTS as u32 * 16),
            ("moon_light", 4),
            ("moon_light_color", 4),
            ("sky_light", 4),
            ("probes", 4),
            ("probe_grid", 4),
            ("wind", 4),
            ("clouds", 4),
            ("cloud_drift", 4),
            ("cloud_shape", 4),
            ("weather", 4),
            ("snow_color", 4),
            ("water", 4),
            ("backdrop", 4),
            ("cluster_grid", 4),
            ("cluster_depth", 4),
        ]
        .map(|(member, floats)| {
            at += floats;
            (member, at - floats)
        })
        .into();
        assert_eq!(u64::from(at) * 4, FRAME_UNIFORM_BYTES);
        assert_eq!(uniform(&module, 0), (at, written));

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
        ];
        assert_eq!(
            members,
            written.map(|(member, float)| (member, float as u32))
        );
    }
}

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

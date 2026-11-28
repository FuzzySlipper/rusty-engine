//! A texture a realizer draws from a Catchlight `.clm` puppet
//! (`render-puppet`, a trial feature, #11213).

use serde::{Deserialize, Serialize};

/// What a puppet texture shows: the puppet in the resource `resource` (its
/// `.clm` bytes), posed at `values` (one per param, in the model's order),
/// over the model-unit rectangle `frame` (`[x0, y0, width, height]`, y up),
/// mirrored across its vertical centre line when `mirror` is set. Each
/// realizer draws it into the texture, straight alpha, when it changes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PuppetTextureSource {
    pub resource: String,
    pub frame: [f32; 4],
    pub mirror: bool,
    pub values: Vec<f32>,
}

/// Compared bit for bit, so an unchanged pose is not sent again.
impl PartialEq for PuppetTextureSource {
    fn eq(&self, other: &Self) -> bool {
        let bits = |values: &[f32]| values.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        self.resource == other.resource
            && self.mirror == other.mirror
            && bits(&self.frame) == bits(&other.frame)
            && bits(&self.values) == bits(&other.values)
    }
}

impl Eq for PuppetTextureSource {}

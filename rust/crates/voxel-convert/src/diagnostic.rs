use std::panic::Location;

use voxel_asset::{VoxelConversionInputDiagnostic, VoxelConversionInputError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversionDiagnostic {
    pub code: &'static str,
    pub path: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversionError {
    diagnostics: Vec<ConversionDiagnostic>,
}

impl ConversionError {
    pub fn one(code: &'static str, path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            diagnostics: vec![ConversionDiagnostic {
                code,
                path: path.into(),
                message: message.into(),
            }],
        }
    }

    pub fn diagnostics(&self) -> &[ConversionDiagnostic] {
        &self.diagnostics
    }
}

impl From<VoxelConversionInputError> for ConversionError {
    fn from(error: VoxelConversionInputError) -> Self {
        Self {
            diagnostics: error
                .diagnostics()
                .iter()
                .map(from_input_diagnostic)
                .collect(),
        }
    }
}

impl std::fmt::Display for ConversionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let first = self
            .diagnostics
            .first()
            .expect("conversion error always has a diagnostic");
        write!(
            formatter,
            "{} at {}: {}",
            first.code, first.path, first.message
        )
    }
}

impl std::error::Error for ConversionError {}

/// What an import does with a fault it perceives in its source. A tool's
/// import refuses it. A running product's content is trusted: its import
/// records the fault as a warning, once for each place that perceives it,
/// and goes on; it still refuses where going on would read out of range,
/// divide by zero or panic, and it does not check each value of its content
/// (each vertex, index, weight or keyframe) at all.
#[derive(Debug)]
pub struct ImportMode<E = ConversionError> {
    trusted: bool,
    warnings: Vec<E>,
    sites: Vec<&'static Location<'static>>,
}

impl<E> ImportMode<E> {
    /// A tool's import: every perceived fault is refused.
    pub fn tool() -> Self {
        Self::new(false)
    }

    /// A trusted runtime import: perceived faults are warnings.
    pub fn trusted() -> Self {
        Self::new(true)
    }

    pub fn new(trusted: bool) -> Self {
        Self {
            trusted,
            warnings: Vec::new(),
            sites: Vec::new(),
        }
    }

    pub fn is_trusted(&self) -> bool {
        self.trusted
    }

    /// Whether the import checks each value of its content, a check whose
    /// cost grows with the content: a tool's does, a trusted one's does not.
    pub fn checks_each_value(&self) -> bool {
        !self.trusted
    }

    /// `error`, a fault the import perceives, for a tool. For a trusted
    /// import, records it as a warning (the first from each calling place)
    /// and returns `Ok`, and the caller goes on.
    #[track_caller]
    pub fn perceived(&mut self, error: E) -> Result<(), E> {
        if !self.trusted {
            return Err(error);
        }
        let site = Location::caller();
        if !self.sites.contains(&site) {
            self.sites.push(site);
            self.warnings.push(error);
        }
        Ok(())
    }

    pub fn warnings(&self) -> &[E] {
        &self.warnings
    }

    pub fn into_warnings(self) -> Vec<E> {
        self.warnings
    }
}

fn from_input_diagnostic(input: &VoxelConversionInputDiagnostic) -> ConversionDiagnostic {
    ConversionDiagnostic {
        code: input.code,
        path: input.path.clone(),
        message: input.message.clone(),
    }
}

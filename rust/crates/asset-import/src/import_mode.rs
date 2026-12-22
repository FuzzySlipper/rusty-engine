use std::panic::Location;

use crate::ImportDiagnostic;

/// What an import does with a fault it perceives in its source. A tool's
/// import refuses it. A running product's content is trusted: its import
/// records the fault as a warning, once for each place that perceives it,
/// and goes on; it still refuses where going on would read out of range,
/// divide by zero or panic, and it does not check each value of its content
/// (each vertex, index, weight or keyframe) at all.
#[derive(Debug)]
pub(crate) struct ImportMode {
    trusted: bool,
    warnings: Vec<ImportDiagnostic>,
    sites: Vec<&'static Location<'static>>,
}

impl ImportMode {
    pub(crate) fn new(trusted: bool) -> Self {
        Self {
            trusted,
            warnings: Vec::new(),
            sites: Vec::new(),
        }
    }

    pub(crate) fn is_trusted(&self) -> bool {
        self.trusted
    }

    /// Whether the import checks each value of its content, a check whose
    /// cost grows with the content: a tool's does, a trusted one's does not.
    pub(crate) fn checks_each_value(&self) -> bool {
        !self.trusted
    }

    /// `fault`, which the import perceives, for a tool. For a trusted
    /// import, records it as a warning (the first from each calling place)
    /// and returns `Ok`, and the caller goes on.
    #[track_caller]
    pub(crate) fn perceived(&mut self, fault: ImportDiagnostic) -> Result<(), ImportDiagnostic> {
        if !self.trusted {
            return Err(fault);
        }
        let site = Location::caller();
        if !self.sites.contains(&site) {
            self.sites.push(site);
            self.warnings.push(fault);
        }
        Ok(())
    }

    pub(crate) fn into_warnings(self) -> Vec<ImportDiagnostic> {
        self.warnings
    }
}

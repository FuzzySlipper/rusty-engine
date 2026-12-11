use crate::validation::validate_catalog;
use crate::{AssetCatalog, CatalogValidationReport};

/// A catalog the Engine holds, in canonical order.
#[derive(Debug, Clone, PartialEq)]
pub struct AdmittedAssetCatalog {
    catalog: AssetCatalog,
}

impl AdmittedAssetCatalog {
    /// A catalog checked by [`validate_catalog`], as a tool admits one.
    pub fn admit(catalog: AssetCatalog) -> Result<Self, CatalogAdmissionError> {
        let catalog = catalog.canonical();
        let report = validate_catalog(&catalog);
        if !report.is_ok() {
            return Err(CatalogAdmissionError::Validation(report));
        }
        Ok(Self { catalog })
    }

    /// A trusted catalog, admitted without checking its entries: resolution
    /// and projection report what they cannot find.
    pub fn trusted(catalog: AssetCatalog) -> Self {
        Self {
            catalog: catalog.canonical(),
        }
    }

    pub fn catalog(&self) -> &AssetCatalog {
        &self.catalog
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum CatalogAdmissionError {
    Validation(CatalogValidationReport),
}

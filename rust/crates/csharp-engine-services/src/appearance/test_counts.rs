thread_local! {
    pub(crate) static GRAPHICS_SNAPSHOT_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static MEDIA_SNAPSHOT_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static RESOURCE_INVENTORY_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static MODEL_SURFACE_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static CHARACTER_BODY_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// By the thread that dyed them: a build's worker, or the caller.
    pub(crate) static GARMENTS_DYED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

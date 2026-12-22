use super::*;
use csharp_engine_services::{ContentBytes, CsharpAppearanceCatalog};

#[derive(Debug)]
pub(crate) struct ContentFile {
    pub(crate) path: Vec<u8>,
    pub(crate) bytes: ContentBytes,
    /// The SHA-256 the content index or the container entry states.
    pub(crate) sha256: Option<[u8; 32]>,
}

/// Exact product content collected once before the native runtime and immutable
/// browser bundle are constructed. Renderer bytes stay inert until C# selects a
/// supported resource through the generated appearance API during `Create`.
pub struct CsharpProductContent {
    pub(crate) source: ProductSource,
    /// The content root within `source`.
    pub(crate) root: String,
    pub(crate) files: Vec<ContentFile>,
    pub(crate) appearance_catalog: CsharpAppearanceCatalog,
    pub(crate) bundles: csharp_engine_services::ProductContentBundles,
}

impl CsharpProductContent {
    /// Admits a loose content directory.
    pub fn admit(root: impl AsRef<Path>) -> Result<Self, CsharpProductRuntimeError> {
        let source = ProductSource::open(root.as_ref()).map_err(content_error)?;
        Self::admit_from(&source, "")
    }

    /// Admits the content under `root` in a staged Product, loose or packed.
    /// Bundle members are left for `OpenBundle`; every other file is read now.
    /// Loose content is the files staging listed in the content index, with
    /// the SHA-256 it wrote for each, taken as written; a container's entries
    /// state their own. A loose root without an index was never staged and
    /// refuses.
    pub fn admit_from(
        source: &ProductSource,
        root: &str,
    ) -> Result<Self, CsharpProductRuntimeError> {
        let bundles = csharp_engine_services::ProductContentBundles::admit(source, root)
            .map_err(|error| CsharpProductRuntimeError::new("CSHARP_CONTENT_BUNDLES", error))?;
        let listed: Vec<(String, Option<[u8; 32]>)> = match source.container() {
            Some(container) => {
                let relative = |path: &str| match root {
                    "" => path.to_owned(),
                    root => path[root.len() + 1..].to_owned(),
                };
                source
                    .files(root)
                    .map_err(content_error)?
                    .into_iter()
                    .map(|path| relative(&path))
                    .filter(|path| !bundles.owns_path(path))
                    .map(|path| {
                        let sha256 = container
                            .entry(&product_container::join(root, &path))
                            .and_then(|entry| product_container::hex_digest(&entry.sha256));
                        (path, sha256)
                    })
                    .collect()
            }
            None => product_container::ContentIndex::read(source, root)
                .map_err(content_error)?
                .ok_or_else(|| {
                    CsharpProductRuntimeError::new(
                        "CSHARP_CONTENT_UNSTAGED",
                        format!(
                            "the content root `{root}` has no {}: it was not staged. Run `rusty dev`, or build the product, and launch the staged Product it writes",
                            product_container::CONTENT_INDEX
                        ),
                    )
                })?
                .files
                .into_iter()
                .filter(|file| !bundles.owns_path(&file.path))
                .map(|file| {
                    let sha256 = product_container::hex_digest(&file.sha256);
                    (file.path, sha256)
                })
                .collect(),
        };
        let paths: Vec<String> = listed
            .iter()
            .map(|(path, _)| product_container::join(root, path))
            .collect();
        let files = read_content(source, &paths)?
            .into_iter()
            .zip(listed)
            .map(|(bytes, (path, sha256))| ContentFile {
                path: path.into_bytes(),
                bytes,
                sha256,
            })
            .collect::<Vec<_>>();
        let appearance_catalog = files
            .iter()
            .find(|file| file.path == b"runtime-appearances.json")
            .map(|file| file.bytes.as_ref());
        let appearance_catalog =
            csharp_engine_services::parse_runtime_appearance_catalog(appearance_catalog)?;
        Ok(Self {
            source: source.clone(),
            root: root.to_owned(),
            files,
            appearance_catalog,
            bundles,
        })
    }
}

/// The bytes of each of `paths`, in order, read on as many threads as the
/// machine runs. Windows scans a file for malware the first time it is
/// opened, so a freshly staged loose Product's tens of thousands of files take
/// minutes to read one at a time; the scans run side by side. The calling
/// thread is one of the readers, and reads alone where no other can start.
fn read_content(
    source: &ProductSource,
    paths: &[String],
) -> Result<Vec<ContentBytes>, CsharpProductRuntimeError> {
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZero::get)
        .min(paths.len().max(1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let reader = || {
        let mut done = Vec::new();
        loop {
            let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(path) = paths.get(index) else {
                return Ok(done);
            };
            // A raw container entry is served from the map.
            match source.content(path) {
                Ok(bytes) => done.push((index, bytes)),
                Err(error) => {
                    // The other readers stop at their next file.
                    next.store(paths.len(), std::sync::atomic::Ordering::Relaxed);
                    return Err(content_error(error));
                }
            }
        }
    };
    let mut read: Vec<Option<ContentBytes>> = vec![None; paths.len()];
    std::thread::scope(|scope| {
        let others: Vec<_> = (1..threads)
            .filter_map(|_| std::thread::Builder::new().spawn_scoped(scope, reader).ok())
            .collect();
        let mut results = vec![reader()];
        results.extend(
            others
                .into_iter()
                .map(|other| other.join().expect("a content reader panicked")),
        );
        for result in results {
            for (index, bytes) in result? {
                read[index] = Some(bytes);
            }
        }
        Ok::<_, CsharpProductRuntimeError>(())
    })?;
    Ok(read
        .into_iter()
        .map(|bytes| bytes.expect("every path was read"))
        .collect())
}

pub(crate) fn content_error(error: product_container::Error) -> CsharpProductRuntimeError {
    let code = match error {
        product_container::Error::InvalidPath(_) => "CSHARP_CONTENT_PATH",
        product_container::Error::NotRegular(_) => "CSHARP_CONTENT_ENTRY",
        _ => "CSHARP_CONTENT_READ",
    };
    CsharpProductRuntimeError::new(code, error.to_string())
}

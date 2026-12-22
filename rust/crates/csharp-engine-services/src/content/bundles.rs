//! Build content bundles, loose or packed, and content containers. Discovery
//! retains metadata only; an open holds its inventory and reads each file when
//! used, keeping no copy of it; references hold the bytes they read.
use super::*;
use crate::composition::CsharpEngineServicesError;
use product_container::{collection_identity, hex_digest, join, Container, ProductSource};
use serde::Deserialize;
use std::{path::Path, sync::OnceLock};

pub const INDEX: &str = ".rusty-bundles.json";

#[derive(Debug, Default)]
pub struct ProductContentBundles {
    /// Absent only for content with no bundle inventory.
    source: Option<Arc<BundleSource>>,
    /// The content root within `source`.
    content_root: String,
    bundles: Vec<AdmittedBundle>,
}

/// A bundle as admitted: its files by content-relative path, and its
/// identity, built from the inventory when a product first reads it and
/// shared by every open.
#[derive(Debug)]
struct AdmittedBundle {
    id: String,
    root: String,
    files: Arc<BTreeMap<String, Inventoried>>,
    identity: Arc<OnceLock<NativeContentSha256>>,
}

/// Where bundle files are read from: a staged Product, or the content files a
/// test supplied (`EngineTestHost`), keyed by content-relative path.
#[derive(Debug)]
enum BundleSource {
    Product(ProductSource),
    Supplied(BTreeMap<String, ContentBytes>),
}

impl BundleSource {
    fn read(&self, path: &str) -> Result<ContentBytes, CsharpEngineServicesError> {
        match self {
            Self::Product(source) => source
                .content(path)
                .map_err(|failure| container_error(&failure)),
            Self::Supplied(files) => files.get(path).cloned().ok_or_else(|| {
                container_error(&product_container::Error::Missing(path.to_owned()))
            }),
        }
    }
}

#[derive(Debug, Deserialize)]
struct Index {
    bundles: Vec<BundleDefinition>,
}

#[derive(Debug, Deserialize)]
struct BundleDefinition {
    id: String,
    root: String,
    files: Vec<FileDefinition>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileDefinition {
    path: String,
    byte_length: u64,
    sha256: String,
}

impl ProductContentBundles {
    /// Read only the bundle inventory; no bundle payload is read here. A loose
    /// Product carries the SDK-generated `.rusty-bundles.json` in its content
    /// root; a container carries the same facts in its own inventory.
    pub fn admit(source: &ProductSource, content_root: &str) -> Result<Self, String> {
        let bundles = match source.container() {
            Some(container) => packed_definitions(container, content_root)?,
            None => {
                let index = join(content_root, INDEX);
                if !source.is_file(&index) {
                    Vec::new()
                } else {
                    let bytes = source.read(&index).map_err(|e| e.to_string())?;
                    serde_json::from_slice::<Index>(&bytes)
                        .map_err(|e| format!("invalid ProductContent bundle inventory: {e}"))?
                        .bundles
                }
            }
        };
        Self::admitted(BundleSource::Product(source.clone()), content_root, bundles)
    }

    /// The inventory among content files a test supplied, as a loose
    /// Product's content root carries it; none without one. Bundle files are
    /// read from the same files when a bundle opens.
    pub fn admit_supplied(files: &BTreeMap<String, ContentBytes>) -> Result<Self, String> {
        let Some(index) = files.get(INDEX) else {
            return Ok(Self::default());
        };
        let bundles = serde_json::from_slice::<Index>(index)
            .map_err(|e| format!("invalid ProductContent bundle inventory: {e}"))?
            .bundles;
        Self::admitted(BundleSource::Supplied(files.clone()), "", bundles)
    }

    /// The SDK wrote the inventory, so it is taken as written; only each
    /// SHA-256 is decoded to the digest the identities are built from.
    fn admitted(
        source: BundleSource,
        content_root: &str,
        definitions: Vec<BundleDefinition>,
    ) -> Result<Self, String> {
        let mut bundles = definitions
            .into_iter()
            .map(|bundle| {
                let prefix = format!("{}/", bundle.root);
                let files = bundle
                    .files
                    .into_iter()
                    .map(|file| {
                        let digest = hex_digest(&file.sha256).ok_or_else(|| {
                            format!("bundle file {}/{} has no SHA-256", bundle.id, file.path)
                        })?;
                        let inventoried = Inventoried {
                            byte_length: file.byte_length,
                            digest,
                        };
                        Ok((format!("{prefix}{}", file.path), inventoried))
                    })
                    .collect::<Result<BTreeMap<_, _>, String>>()?;
                Ok(AdmittedBundle {
                    id: bundle.id,
                    root: bundle.root,
                    files: Arc::new(files),
                    identity: Arc::default(),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        bundles.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(Self {
            source: Some(Arc::new(source)),
            content_root: content_root.to_owned(),
            bundles,
        })
    }

    /// Whether `path` is the reserved bundle inventory or under a declared
    /// bundle root. The product runtime leaves such paths out of the eager
    /// content it reads at admission (the `Create` content and the renderer
    /// resources); bundles load them on demand.
    pub fn owns_path(&self, path: &str) -> bool {
        path == INDEX
            || self
                .bundles
                .iter()
                .any(|b| path.starts_with(&format!("{}/", b.root)))
    }

    /// Open a bundle from its inventory alone; no file body is read until used.
    fn load(&self, id: &str) -> Option<OpenBundle> {
        let bundle = self.bundles.iter().find(|b| b.id == id)?;
        Some(OpenBundle {
            identity: Arc::clone(&bundle.identity),
            files: Arc::new(BundleFiles::new(Store::Build {
                source: Arc::clone(self.source.as_ref()?),
                content_root: self.content_root.clone(),
                prefix: format!("{}/", bundle.root),
                files: Arc::clone(&bundle.files),
            })),
        })
    }
}

/// A container's bundles under `content_root`, with content-relative roots and
/// bundle-relative file paths, as the loose inventory records them. A bundle
/// holds every entry under its root, as staging inventoried it: an entry names
/// one bundle, and overlapping roots share their files.
fn packed_definitions(
    container: &product_container::Container,
    content_root: &str,
) -> Result<Vec<BundleDefinition>, String> {
    container
        .bundles()
        .iter()
        .map(|bundle| {
            let root = match content_root {
                "" => Some(bundle.root.as_str()),
                prefix => bundle
                    .root
                    .strip_prefix(prefix)
                    .and_then(|root| root.strip_prefix('/')),
            }
            .ok_or_else(|| format!("bundle {} lies outside the content root", bundle.id))?;
            let under = format!("{}/", bundle.root);
            let files = container
                .entries()
                .iter()
                .filter(|entry| entry.path.starts_with(&under))
                .map(|entry| FileDefinition {
                    path: entry.path[under.len()..].to_owned(),
                    byte_length: entry.byte_length,
                    sha256: entry.sha256.clone(),
                })
                .collect();
            Ok(BundleDefinition {
                id: bundle.id.clone(),
                root: root.to_owned(),
                files,
            })
        })
        .collect()
}

/// One file's facts from a bundle inventory.
#[derive(Debug)]
struct Inventoried {
    byte_length: u64,
    digest: [u8; 32],
}

/// Where an open bundle's files come from.
enum Store {
    /// A container: paths are container-relative. Opening checked its header
    /// and inventory.
    Container(Arc<Container>),
    /// A build bundle: `files` by content-relative path (`prefix` is the
    /// bundle root and `/`), read from `source` under `content_root`.
    Build {
        source: Arc<BundleSource>,
        content_root: String,
        prefix: String,
        files: Arc<BTreeMap<String, Inventoried>>,
    },
}

/// An open bundle's files: its inventory, each file read when used. A read
/// keeps nothing: its bytes live as long as whoever holds them (a reference,
/// a resource made from it). A raw container entry is served from the map.
/// References keep the inventory (and a container's map) alive after their
/// bundle closes.
pub(crate) struct BundleFiles {
    store: Store,
}

impl BundleFiles {
    fn new(store: Store) -> Self {
        Self { store }
    }

    /// The prefix that turns a bundle-relative path into a content path.
    fn prefix(&self) -> &str {
        match &self.store {
            Store::Container(_) => "",
            Store::Build { prefix, .. } => prefix,
        }
    }

    /// The inventory's SHA-256 for the file at `path`, if it lists one.
    fn digest(&self, path: &str) -> Option<[u8; 32]> {
        match &self.store {
            Store::Container(container) => hex_digest(&container.entry(path)?.sha256),
            Store::Build { files, .. } => Some(files.get(path)?.digest),
        }
    }

    /// The file's bytes, or none when the inventory has no such file. A listed
    /// file that cannot be read (missing, or a corrupt compressed entry)
    /// refuses, naming the file.
    pub(crate) fn bytes(
        &self,
        path: &str,
    ) -> Result<Option<ContentBytes>, CsharpEngineServicesError> {
        let bytes = match &self.store {
            Store::Container(container) => match container.content(path) {
                Ok(bytes) => bytes,
                Err(product_container::Error::Missing(_)) => return Ok(None),
                Err(failure) => return Err(container_error(&failure)),
            },
            Store::Build {
                source,
                content_root,
                files,
                ..
            } => {
                if !files.contains_key(path) {
                    return Ok(None);
                }
                // Staging wrote the inventory's SHA-256 from these same bytes,
                // so it is trusted rather than recomputed; a body changed after
                // staging gets a new identity on the next restage.
                source.read(&join(content_root, path))?
            }
        };
        Ok(Some(bytes))
    }

    /// The file at content path `path` as admitted content, if listed, with
    /// the identity its inventory states. An entry whose recorded SHA-256 is
    /// not hex has no digest and takes a counted id.
    pub(super) fn content(
        self: &Arc<Self>,
        path: &str,
    ) -> Result<Option<AdmittedContent>, CsharpEngineServicesError> {
        let Some(bytes) = self.bytes(path)? else {
            return Ok(None);
        };
        Ok(Some(AdmittedContent {
            path: path.to_owned(),
            identity: self
                .digest(path)
                .map(|digest| super::ContentIdentity::stated(&digest))
                .unwrap_or_else(super::ContentIdentity::made),
            bytes,
            transient: false,
            files: super::ContentFiles::Bundle(Arc::clone(self)),
        }))
    }
}

/// One open bundle: a build bundle or a container, read on use.
struct OpenBundle {
    /// Built on first read: most products never ask for it.
    identity: Arc<OnceLock<NativeContentSha256>>,
    files: Arc<BundleFiles>,
}

impl OpenBundle {
    fn container(container: Container) -> Self {
        Self {
            identity: Arc::default(),
            files: Arc::new(BundleFiles::new(Store::Container(Arc::new(container)))),
        }
    }

    /// [`collection_identity`] over the inventory's path and SHA-256 values;
    /// no file is read. A container entry whose SHA-256 is not hex refuses.
    fn identity(&self) -> Result<NativeContentSha256, product_container::Error> {
        if let Some(identity) = self.identity.get() {
            return Ok(*identity);
        }
        let digest = match &self.files.store {
            Store::Container(container) => container.identity()?,
            Store::Build { prefix, files, .. } => collection_identity(
                files
                    .iter()
                    .map(|(path, file)| (&path[prefix.len()..], file.digest))
                    .collect(),
            ),
        };
        Ok(*self.identity.get_or_init(|| sha256_words(&digest)))
    }

    /// Bundle-relative path, SHA-256 and length of every file, in path order.
    fn entries(&self) -> Vec<(String, NativeContentSha256, u64)> {
        match &self.files.store {
            Store::Container(container) => container
                .entries()
                .iter()
                .filter_map(|entry| {
                    let sha256 = sha256_words(&hex_digest(&entry.sha256)?);
                    Some((entry.path.clone(), sha256, entry.byte_length))
                })
                .collect(),
            Store::Build { prefix, files, .. } => files
                .iter()
                .map(|(path, file)| {
                    (
                        path[prefix.len()..].to_owned(),
                        sha256_words(&file.digest),
                        file.byte_length,
                    )
                })
                .collect(),
        }
    }

    /// The file at bundle-relative `path`.
    fn reference(&self, path: &str) -> Result<Option<AdmittedContent>, CsharpEngineServicesError> {
        self.files
            .content(&format!("{}{path}", self.files.prefix()))
    }

    /// The file at content path `path`, when the inventory lists it with `hash`.
    fn resolve(
        &self,
        path: &str,
        hash: NativeContentSha256,
    ) -> Result<Option<AdmittedContent>, CsharpEngineServicesError> {
        match self.files.digest(path) {
            Some(digest) if sha256_words(&digest) == hash => self.files.content(path),
            _ => Ok(None),
        }
    }
}

#[derive(Default)]
pub(super) struct BundleState {
    pub(super) source: ProductContentBundles,
    open: BTreeMap<u64, OpenBundle>,
    next: u64,
}

impl BundleState {
    pub(super) fn resolve(
        &self,
        path: &str,
        hash: NativeContentSha256,
    ) -> Result<Option<AdmittedContent>, CsharpEngineServicesError> {
        for bundle in self.open.values() {
            if let Some(content) = bundle.resolve(path, hash)? {
                return Ok(Some(content));
            }
        }
        Ok(None)
    }

    fn insert(&mut self, bundle: OpenBundle) -> NativeContentBundleHandle {
        self.next += 1;
        self.open.insert(self.next, bundle);
        NativeContentBundleHandle { value: self.next }
    }

    fn open(
        &self,
        handle: NativeContentBundleHandle,
    ) -> Result<&OpenBundle, CsharpEngineServicesError> {
        self.open
            .get(&handle.value)
            .ok_or_else(|| not_live("bundle"))
    }
}

pub(super) unsafe extern "C" fn list_bundles(
    context: *mut c_void,
    result: *mut NativeContentBundleInfoResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeContentBridge| {
            let ids: Vec<String> = bridge
                .bundles
                .source
                .bundles
                .iter()
                .map(|b| b.id.clone())
                .collect();
            let infos = ids
                .iter()
                .zip(&bridge.bundles.source.bundles)
                .map(|(id, b)| NativeContentBundleInfo {
                    id: NativeUtf8Slice {
                        bytes: id.as_ptr(),
                        len: id.len(),
                    },
                    file_count: b.files.len() as u64,
                    byte_length: b.files.values().map(|f| f.byte_length).sum(),
                })
                .collect::<Vec<_>>();
            let result = NativeContentBundleInfoResult {
                bundles: infos.as_ptr(),
                bundles_len: infos.len(),
            };
            bridge.borrowed.hold((ids, infos));
            Ok::<_, CsharpEngineServicesError>(result)
        },
    )
}

pub(super) unsafe extern "C" fn open_bundle(
    context: *mut c_void,
    request: *const NativeContentBundleOpenRequest,
    result: *mut NativeContentBundleHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeContentBridge| {
            let id = borrowed_utf8((*request).id.bytes, (*request).id.len, "bundle ID")?;
            let bundle = bridge.bundles.source.load(id);
            bundle
                .map(|bundle| bridge.bundles.insert(bundle))
                .ok_or_else(|| missing(format!("the product declares no bundle `{id}`")))
        },
    )
}

pub(super) unsafe extern "C" fn open_container(
    context: *mut c_void,
    request: *const NativeContentContainerOpenRequest,
    result: *mut NativeContentBundleHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeContentBridge| {
            let path = borrowed_utf8((*request).path.bytes, (*request).path.len, "container path")?;
            // A relative path names a container installed beside the Product.
            let path = match &bridge.installed {
                Some(installed) => installed.join(path),
                None => Path::new(path).to_owned(),
            };
            let container = Container::open(&path).map_err(|failure| container_error(&failure))?;
            Ok::<_, CsharpEngineServicesError>(
                bridge.bundles.insert(OpenBundle::container(container)),
            )
        },
    )
}

pub(super) unsafe extern "C" fn pack_container(
    context: *mut c_void,
    request: *const NativeContentContainerPackRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, &mut (), error, |_: &mut RuntimeContentBridge| {
        let request = &*request;
        let directory = borrowed_utf8(request.directory.bytes, request.directory.len, "directory")?;
        let output = borrowed_utf8(request.output.bytes, request.output.len, "output")?;
        product_container::pack_content(Path::new(directory), Path::new(output), request.compress)
            .map(drop)
            .map_err(|failure| container_error(&failure))
    })
}

pub(super) unsafe extern "C" fn read_bundle_identity(
    context: *mut c_void,
    bundle: NativeContentBundleHandle,
    result: *mut NativeContentSha256,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeContentBridge| {
            let identity = bridge.bundles.open(bundle)?.identity();
            identity.map_err(|failure| container_error(&failure))
        },
    )
}

pub(super) unsafe extern "C" fn destroy_bundle(
    context: *mut c_void,
    handle: NativeContentBundleHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeContentBridge| {
            bridge
                .bundles
                .open
                .remove(&handle.value)
                .map(drop)
                .ok_or_else(|| not_live("bundle"))
        },
    )
}

pub(super) unsafe extern "C" fn read_bundle_files(
    context: *mut c_void,
    bundle: NativeContentBundleHandle,
    result: *mut NativeContentReferenceInfoResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeContentBridge| {
            let entries = bridge
                .bundles
                .open(bundle)?
                .entries()
                .into_iter()
                .map(|(path, sha256, length)| (path, Some(sha256), length))
                .collect();
            Ok::<_, CsharpEngineServicesError>(bridge.retain_info(entries))
        },
    )
}

pub(super) unsafe extern "C" fn open_bundle_reference(
    context: *mut c_void,
    request: *const NativeContentBundleReferenceRequest,
    result: *mut NativeContentReferenceHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeContentBridge| {
            let request = &*request;
            let path = borrowed_utf8(request.path.bytes, request.path.len, "bundle file")?;
            let file = bridge.bundles.open(request.bundle)?.reference(path)?;
            file.map(|file| bridge.retain(file))
                .ok_or_else(|| missing(format!("the bundle has no file `{path}`")))
        },
    )
}

/// A container failure as a Content refusal: its `PRODUCT_*` code and a
/// message naming the file.
fn container_error(failure: &product_container::Error) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new(failure.code(), failure.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composition::ABI_OK;
    use std::{fs, path::Path};

    fn loose(root: &Path) -> ProductSource {
        ProductSource::open(root).unwrap()
    }

    fn text(value: &str) -> NativeUtf8Slice {
        NativeUtf8Slice {
            bytes: value.as_ptr(),
            len: value.len(),
        }
    }

    fn fixture(root: &Path) {
        fs::create_dir(root.join("rules")).unwrap();
        fs::create_dir(root.join("unused")).unwrap();
        fs::write(root.join("rules/a.json"), b"{\"id\":1}").unwrap();
        let file = |path: &str| serde_json::json!({"path":path,"byteLength":8,"sha256":format!("{:x}", Sha256::digest(b"{\"id\":1}"))});
        fs::write(
            root.join(INDEX),
            serde_json::to_vec(&serde_json::json!({"bundles":[
                {"id":"rules","root":"rules","files":[file("a.json")]},
                {"id":"unused","root":"unused","files":[file("missing.json")]}
            ]}))
            .unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn discovery_is_metadata_only_and_reference_ownership_survives_bundle_close() {
        let directory = tempfile::tempdir().unwrap();
        fixture(directory.path());
        let source = ProductContentBundles::admit(&loose(directory.path()), "").unwrap();
        assert!(source.owns_path("rules/a.json"));
        assert!(!source.owns_path("rules-other/a.json"));
        let mut bridge = RuntimeContentBridge::new(BTreeMap::new());
        bridge.bind_bundles(source);
        let context = (&mut bridge as *mut RuntimeContentBridge).cast();
        let mut bundle = NativeContentBundleHandle::default();
        assert_eq!(
            unsafe {
                open_bundle(
                    context,
                    &NativeContentBundleOpenRequest { id: text("rules") },
                    &mut bundle,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(bridge.bundles.open.len(), 1);
        let mut reference = NativeContentReferenceHandle::default();
        assert_eq!(
            unsafe {
                open_bundle_reference(
                    context,
                    &NativeContentBundleReferenceRequest {
                        bundle,
                        path: text("a.json"),
                    },
                    &mut reference,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let weak = bridge.retained_bytes(reference).unwrap().downgrade();
        assert_eq!(
            unsafe { destroy_bundle(context, bundle, std::ptr::null_mut()) },
            ABI_OK
        );
        assert!(bridge.bundles.open.is_empty());
        assert_eq!(
            bridge.retained_bytes(reference).unwrap().as_ref(),
            b"{\"id\":1}"
        );
        assert!(weak.upgrade().is_some());
        assert_eq!(
            unsafe { super::super::destroy_reference(context, reference, std::ptr::null_mut()) },
            ABI_OK
        );
        assert!(weak.upgrade().is_none());
        // Closing and reopening uses the same build identity, with no leaked
        // implicit catalog mount.
        assert_eq!(
            unsafe {
                open_bundle(
                    context,
                    &NativeContentBundleOpenRequest { id: text("rules") },
                    &mut bundle,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            unsafe { destroy_bundle(context, bundle, std::ptr::null_mut()) },
            ABI_OK
        );
        assert!(bridge.bundles.open.is_empty());
    }

    fn bundle_file(path: &str, bytes: &[u8]) -> serde_json::Value {
        serde_json::json!({"path": path, "byteLength": bytes.len(), "sha256": format!("{:x}", Sha256::digest(bytes))})
    }

    /// Opening costs the inventory: a bundle whose files are missing or
    /// changed still opens with its inventory's entries and identity, and
    /// each read reads only its own file, refusing one that is gone. The
    /// inventory's SHA-256 is trusted, so an edit reads under the staged
    /// identity.
    #[test]
    fn opening_reads_no_bodies_and_each_read_reads_only_its_file() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("world");
        fs::create_dir(&root).unwrap();
        let bodies: [(&str, &[u8]); 3] = [
            ("a.json", b"{\"a\":1}"),
            ("gone.bin", b"gone"),
            ("same.txt", b"before"),
        ];
        for (path, bytes) in bodies {
            fs::write(root.join(path), bytes).unwrap();
        }
        fs::write(
            directory.path().join(INDEX),
            serde_json::to_vec(
                &serde_json::json!({"bundles": [{"id": "world", "root": "world",
                "files": bodies.map(|(path, bytes)| bundle_file(path, bytes))}]}),
            )
            .unwrap(),
        )
        .unwrap();
        let source = ProductContentBundles::admit(&loose(directory.path()), "").unwrap();
        let intact = source.load("world").unwrap().identity().unwrap();
        // The value products compare and keep (Rusty Tales writes it into
        // saves and computes the same formula over a directory): SHA-256 over
        // each path, a zero byte and the file's SHA-256, in path order,
        // computed independently for these three files.
        assert_eq!(
            [intact.word0, intact.word1, intact.word2, intact.word3],
            [
                0x57d7ed4ff61713bc,
                0xcf7dbba3496ad169,
                0x40454aa51425301a,
                0x9890c62167c03f03
            ]
        );

        fs::remove_file(root.join("gone.bin")).unwrap();
        fs::write(root.join("same.txt"), b"after, and longer").unwrap();
        let mut bridge = RuntimeContentBridge::new(BTreeMap::new());
        bridge.bind_bundles(source);
        let context = (&mut bridge as *mut RuntimeContentBridge).cast();
        let mut bundle = NativeContentBundleHandle::default();
        assert_eq!(
            unsafe {
                open_bundle(
                    context,
                    &NativeContentBundleOpenRequest { id: text("world") },
                    &mut bundle,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let open = &bridge.bundles.open[&bundle.value];
        assert_eq!(open.identity().unwrap(), intact);
        assert_eq!(
            open.entries()
                .into_iter()
                .map(|(path, _, length)| (path, length))
                .collect::<Vec<_>>(),
            [("a.json", 7), ("gone.bin", 4), ("same.txt", 6)]
                .map(|(path, length)| (path.to_owned(), length))
        );
        let a = open.reference("a.json").unwrap().unwrap();
        assert_eq!(a.path, "world/a.json");
        assert_eq!(a.bytes.as_ref(), b"{\"a\":1}");
        let same = open.reference("same.txt").unwrap().unwrap();
        assert_eq!(same.bytes.as_ref(), b"after, and longer");
        assert_eq!(
            same.identity.sha256(),
            Some(sha256_words(&Sha256::digest(b"before")))
        );
        let refusal = open.reference("gone.bin").err().unwrap();
        assert_eq!(refusal.code(), "PRODUCT_SOURCE_MISSING");
        assert!(
            refusal.detail().contains("gone.bin"),
            "{}",
            refusal.detail()
        );
        assert!(open.reference("absent.json").unwrap().is_none());
    }

    #[test]
    fn retained_source_keeps_only_its_own_dependency_collection() {
        let directory = tempfile::tempdir().unwrap();
        let mut definitions = Vec::new();
        for root in ["actors", "other"] {
            fs::create_dir(directory.path().join(root)).unwrap();
            let mut files = Vec::new();
            for (path, bytes) in [
                ("model.glb", b"model".as_slice()),
                ("skin.png", root.as_bytes()),
            ] {
                fs::write(directory.path().join(root).join(path), bytes).unwrap();
                files.push(serde_json::json!({"path": path, "byteLength": bytes.len(), "sha256": format!("{:x}", Sha256::digest(bytes))}));
            }
            definitions.push(serde_json::json!({"id": root, "root": root, "files": files}));
        }
        fs::write(
            directory.path().join(INDEX),
            serde_json::to_vec(&serde_json::json!({"bundles": definitions})).unwrap(),
        )
        .unwrap();
        let source = ProductContentBundles::admit(&loose(directory.path()), "").unwrap();
        let actors = source.load("actors").unwrap();
        let other = source.load("other").unwrap();
        let retained = actors.reference("model.glb").unwrap().unwrap();
        // A dependency read keeps nothing once its bytes are dropped.
        let dependency = retained
            .files
            .get("actors/skin.png")
            .unwrap()
            .unwrap()
            .downgrade();
        assert!(dependency.upgrade().is_none());
        drop(actors);
        drop(other);
        assert_eq!(
            retained
                .files
                .get("actors/skin.png")
                .unwrap()
                .unwrap()
                .as_ref(),
            b"actors"
        );
        assert!(retained.files.get("other/skin.png").unwrap().is_none());
    }

    #[test]
    fn packed_bundles_open_with_the_loose_identity() {
        for compress in [false, true] {
            packed_bundle_parity(compress);
        }
    }

    fn packed_bundle_parity(compress: bool) {
        use product_container::{write, Body, Bundle, NewEntry};
        let directory = tempfile::tempdir().unwrap();
        fixture(directory.path());
        let out = directory.path().join("product.rpak");
        let entries = vec![
            NewEntry {
                path: "content/rules/a.json".into(),
                bundle: Some("rules".into()),
                body: Body::Bytes(b"{\"id\":1}"),
            },
            NewEntry {
                path: "content/loose.txt".into(),
                bundle: None,
                body: Body::Bytes(b"loose"),
            },
        ];
        let bundles = vec![Bundle {
            id: "rules".into(),
            root: "content/rules".into(),
        }];
        write(&out, entries, bundles, compress).unwrap();
        let packed =
            ProductContentBundles::admit(&ProductSource::open(&out).unwrap(), "content").unwrap();
        let loose = ProductContentBundles::admit(&loose(directory.path()), "").unwrap();
        assert!(packed.owns_path("rules/a.json") && !packed.owns_path("loose.txt"));
        let (packed, loose) = (packed.load("rules").unwrap(), loose.load("rules").unwrap());
        assert_eq!(
            packed.reference("a.json").unwrap().unwrap().path,
            "rules/a.json"
        );
        assert_eq!(
            packed.reference("a.json").unwrap().unwrap().bytes.as_ref(),
            loose.reference("a.json").unwrap().unwrap().bytes.as_ref()
        );
        assert_eq!(
            packed
                .reference("a.json")
                .unwrap()
                .unwrap()
                .identity
                .sha256(),
            loose
                .reference("a.json")
                .unwrap()
                .unwrap()
                .identity
                .sha256()
        );
    }

    /// Overlapping and identical roots share their files: each bundle opens
    /// the same entries, identities and bytes loose and packed, though a
    /// packed entry names only the first bundle it falls under.
    #[test]
    fn overlapping_bundles_open_alike_loose_and_packed() {
        use product_container::{write, Body, Bundle, NewEntry};
        let directory = tempfile::tempdir().unwrap();
        let files: [(&str, &[u8]); 2] =
            [("rooms/hall.json", b"[1]"), ("rooms/sub/item.json", b"[2]")];
        for (path, bytes) in files {
            let file = directory.path().join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, bytes).unwrap();
        }
        let roots = [("a", "rooms"), ("b", "rooms/sub"), ("c", "rooms")];
        let inventory = roots.map(|(id, root)| {
            let files: Vec<_> = files
                .iter()
                .filter_map(|(path, bytes)| {
                    let relative = path.strip_prefix(&format!("{root}/"))?;
                    Some(bundle_file(relative, bytes))
                })
                .collect();
            serde_json::json!({"id": id, "root": root, "files": files})
        });
        fs::write(
            directory.path().join(INDEX),
            serde_json::to_vec(&serde_json::json!({"bundles": inventory})).unwrap(),
        )
        .unwrap();
        let out = directory.path().join("product.rpak");
        let entries = files
            .iter()
            .map(|(path, bytes)| NewEntry {
                path: format!("content/{path}"),
                bundle: Some("a".into()),
                body: Body::Bytes(bytes),
            })
            .collect();
        let bundles = roots
            .iter()
            .map(|(id, root)| Bundle {
                id: (*id).into(),
                root: format!("content/{root}"),
            })
            .collect();
        write(&out, entries, bundles, false).unwrap();
        let packed =
            ProductContentBundles::admit(&ProductSource::open(&out).unwrap(), "content").unwrap();
        let loose = ProductContentBundles::admit(&loose(directory.path()), "").unwrap();
        for (id, _) in roots {
            let (packed, loose) = (packed.load(id).unwrap(), loose.load(id).unwrap());
            assert_eq!(
                packed.identity().unwrap(),
                loose.identity().unwrap(),
                "{id}"
            );
            assert_eq!(packed.entries(), loose.entries(), "{id}");
            for (path, _, _) in loose.entries() {
                assert_eq!(
                    packed.reference(&path).unwrap().unwrap().bytes,
                    loose.reference(&path).unwrap().unwrap().bytes,
                    "{id}/{path}"
                );
            }
        }
        assert_eq!(packed.load("b").unwrap().entries().len(), 1);
    }

    fn diagnostic_code(receipt: NativeOperationErrorReceipt) -> (String, String) {
        assert_eq!(receipt.diagnostics_len, 1);
        let diagnostic = unsafe { *receipt.diagnostics };
        let text = |value: NativeUtf8Slice| unsafe {
            String::from_utf8(std::slice::from_raw_parts(value.bytes, value.len).to_vec()).unwrap()
        };
        (text(diagnostic.code), text(diagnostic.message))
    }

    /// A content directory packed on its own opens at run time as a bundle:
    /// text, bytes and a GLB whose relative image resolves in the same
    /// container, with the same identity raw or compressed; references outlive
    /// the bundle; unreadable containers refuse with codes naming the file.
    #[test]
    fn a_packed_content_container_opens_as_a_bundle_and_bad_containers_refuse() {
        use crate::appearance::tests::RGBA_PNG;
        use crate::render_resources::{tests::external_image_glb, RenderResourceImports};
        let directory = tempfile::tempdir().unwrap();
        let module = directory.path().join("module");
        fs::create_dir_all(module.join("models")).unwrap();
        fs::write(module.join("module.json"), b"{\"id\":\"walls\"}").unwrap();
        fs::write(module.join("general.bin"), [0_u8, 1, 255]).unwrap();
        let character = include_bytes!(
            "../../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
        );
        fs::write(
            module.join("models/character.glb"),
            external_image_glb(character, "skin.png"),
        )
        .unwrap();
        fs::write(module.join("models/skin.png"), RGBA_PNG).unwrap();

        let mut bridge = RuntimeContentBridge::new(BTreeMap::new());
        let context = (&mut bridge as *mut RuntimeContentBridge).cast();
        let open = |path: &Path| {
            let path = path.to_str().unwrap();
            let mut bundle = NativeContentBundleHandle::default();
            let mut receipt: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
            let status = unsafe {
                open_container(
                    context,
                    &NativeContentContainerOpenRequest { path: text(path) },
                    &mut bundle,
                    &mut receipt,
                )
            };
            (status == ABI_OK)
                .then_some(bundle)
                .ok_or_else(|| diagnostic_code(receipt))
        };
        let pack = |out: &Path, compress: bool| {
            let mut receipt: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
            let request = NativeContentContainerPackRequest {
                directory: text(module.to_str().unwrap()),
                output: text(out.to_str().unwrap()),
                compress,
            };
            let status = unsafe { pack_container(context, &request, &mut receipt) };
            (status == ABI_OK)
                .then_some(())
                .ok_or_else(|| diagnostic_code(receipt))
        };
        assert_eq!(
            pack(&module.join("inside.rpak"), false).unwrap_err().0,
            "PRODUCT_PACK_OVERLAP"
        );
        let mut identities = Vec::new();
        for compress in [false, true] {
            let out = directory.path().join(format!("walls-{compress}.rpak"));
            pack(&out, compress).unwrap();
            let bundle = open(&out).unwrap();
            let mut identity = NativeContentSha256::default();
            assert_eq!(
                unsafe {
                    read_bundle_identity(context, bundle, &mut identity, std::ptr::null_mut())
                },
                ABI_OK
            );
            identities.push(identity);
            let mut files = NativeContentReferenceInfoResult {
                references: std::ptr::null(),
                references_len: 0,
            };
            assert_eq!(
                unsafe { read_bundle_files(context, bundle, &mut files, std::ptr::null_mut()) },
                ABI_OK
            );
            assert_eq!(files.references_len, 4);
            let reference = |path: &str| {
                let mut reference = NativeContentReferenceHandle::default();
                assert_eq!(
                    unsafe {
                        open_bundle_reference(
                            context,
                            &NativeContentBundleReferenceRequest {
                                bundle,
                                path: text(path),
                            },
                            &mut reference,
                            std::ptr::null_mut(),
                        )
                    },
                    ABI_OK,
                    "{path}"
                );
                reference
            };
            let manifest = reference("module.json");
            let general = reference("general.bin");
            let model = reference("models/character.glb");
            assert_eq!(
                unsafe { destroy_bundle(context, bundle, std::ptr::null_mut()) },
                ABI_OK
            );
            assert_eq!(
                bridge.retained_bytes(manifest).unwrap().as_ref(),
                b"{\"id\":\"walls\"}"
            );
            assert_eq!(
                bridge.retained_bytes(general).unwrap().as_ref(),
                [0, 1, 255]
            );
            let model = bridge.retained_content(model).unwrap();
            assert_eq!(model.path, "models/character.glb");
            RenderResourceImports::default()
                .animated(model, false)
                .expect("the GLB's relative image resolves in its container");
        }
        assert_eq!(
            identities[0], identities[1],
            "compression changed the identity"
        );

        let packed = fs::read(directory.path().join("walls-false.rpak")).unwrap();
        // An entry whose recorded SHA-256 is not hex opens; reading the
        // identity refuses, as the open did before.
        let opaque = directory.path().join("opaque.rpak");
        let mut bytes = packed.clone();
        let offset = u64::from_le_bytes(bytes[8..16].try_into().unwrap()) as usize;
        let mut inventory: serde_json::Value = serde_json::from_slice(&bytes[offset..]).unwrap();
        inventory["entries"][0]["sha256"] = "opaque".into();
        bytes.truncate(offset);
        bytes.extend(serde_json::to_vec(&inventory).unwrap());
        let (len, total) = ((bytes.len() - offset) as u64, bytes.len() as u64);
        bytes[16..24].copy_from_slice(&len.to_le_bytes());
        bytes[24..32].copy_from_slice(&total.to_le_bytes());
        fs::write(&opaque, bytes).unwrap();
        let bundle = open(&opaque).unwrap();
        let mut identity = NativeContentSha256::default();
        let mut receipt: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        assert_ne!(
            unsafe { read_bundle_identity(context, bundle, &mut identity, &mut receipt) },
            ABI_OK
        );
        assert_eq!(diagnostic_code(receipt).0, "PRODUCT_CONTAINER_CORRUPT");
        assert_eq!(
            unsafe { destroy_bundle(context, bundle, std::ptr::null_mut()) },
            ABI_OK
        );
        let truncated = directory.path().join("truncated.rpak");
        fs::write(&truncated, &packed[..packed.len() - 10]).unwrap();
        let corrupt = directory.path().join("corrupt.rpak");
        let mut inventory_outside = packed.clone();
        inventory_outside[8..16].copy_from_slice(&(u64::MAX - 1).to_le_bytes());
        fs::write(&corrupt, inventory_outside).unwrap();
        let text_file = directory.path().join("notes.txt");
        fs::write(&text_file, b"not a container").unwrap();
        for (path, code) in [
            (&truncated, "PRODUCT_CONTAINER_TRUNCATED"),
            (&corrupt, "PRODUCT_CONTAINER_CORRUPT"),
            // The magic is not read: a short file is truncated.
            (&text_file, "PRODUCT_CONTAINER_TRUNCATED"),
            (&directory.path().join("absent.rpak"), "PRODUCT_SOURCE_IO"),
        ] {
            let (actual, message) = open(path).unwrap_err();
            assert_eq!(actual, code);
            assert!(message.contains(path.to_str().unwrap()), "{message}");
        }
        assert!(bridge.bundles.open.is_empty());
    }

    /// A compressed entry that fails to decompress refuses each lazy read
    /// (a reference, a resolve, a dependency lookup) with the container's code
    /// and a message naming the container and the entry.
    #[test]
    fn an_unreadable_container_entry_refuses_with_the_container_code() {
        let directory = tempfile::tempdir().unwrap();
        let module = directory.path().join("module");
        fs::create_dir_all(module.join("data")).unwrap();
        fs::write(module.join("module.json"), b"{\"id\":\"tables\"}").unwrap();
        fs::write(module.join("data/table.json"), "[1,2,3],".repeat(4096)).unwrap();
        let out = directory.path().join("tables.rpak");
        product_container::pack_content(&module, &out, true).unwrap();
        let entry = Container::open(&out)
            .unwrap()
            .entry("data/table.json")
            .unwrap()
            .clone();
        assert!(
            entry.zstd_length.is_some(),
            "the table is stored compressed"
        );
        // Break the zstd frame magic: the header and inventory stay valid.
        let mut bytes = fs::read(&out).unwrap();
        bytes[entry.offset as usize..entry.offset as usize + 4].copy_from_slice(b"XXXX");
        fs::write(&out, bytes).unwrap();

        let mut bridge = RuntimeContentBridge::new(BTreeMap::new());
        let context = (&mut bridge as *mut RuntimeContentBridge).cast();
        let path = out.to_str().unwrap();
        let mut bundle = NativeContentBundleHandle::default();
        let mut receipt: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                open_container(
                    context,
                    &NativeContentContainerOpenRequest { path: text(path) },
                    &mut bundle,
                    &mut receipt,
                )
            },
            ABI_OK
        );
        let corrupt = |(code, message): (String, String)| {
            assert_eq!(code, "PRODUCT_CONTAINER_CORRUPT");
            assert!(
                message.contains(path) && message.contains("data/table.json"),
                "{message}"
            );
        };
        let open_reference = |file: &str| {
            let mut reference = NativeContentReferenceHandle::default();
            let mut receipt: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
            let status = unsafe {
                open_bundle_reference(
                    context,
                    &NativeContentBundleReferenceRequest {
                        bundle,
                        path: text(file),
                    },
                    &mut reference,
                    &mut receipt,
                )
            };
            (status == ABI_OK)
                .then_some(reference)
                .ok_or_else(|| diagnostic_code(receipt))
        };
        corrupt(open_reference("data/table.json").unwrap_err());

        let mut resolved = NativeContentReferenceHandle::default();
        let mut receipt: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                super::super::resolve_reference(
                    context,
                    &NativeContentResolveRequest {
                        path: text("data/table.json"),
                        sha256: sha256_words(&hex_digest(&entry.sha256).unwrap()),
                    },
                    &mut resolved,
                    &mut receipt,
                )
            },
            0
        );
        corrupt(diagnostic_code(receipt));

        // A readable file's dependency context reports the same refusal.
        let manifest = open_reference("module.json").unwrap();
        let refusal = bridge
            .retained_content(manifest)
            .unwrap()
            .files
            .get("data/table.json")
            .unwrap_err();
        corrupt((refusal.code().to_owned(), refusal.detail().to_owned()));
    }

    /// A relative container path names a container in the Product's
    /// installed-content directory; an absolute path is used as given, and a
    /// missing container refuses with the absolute path it looked at.
    #[test]
    fn a_relative_container_path_resolves_in_the_installed_directory() {
        let directory = tempfile::tempdir().unwrap();
        let module = directory.path().join("module");
        fs::create_dir_all(&module).unwrap();
        fs::write(module.join("module.json"), b"{\"id\":\"data\"}").unwrap();
        let installed = directory.path().join("installed");
        fs::create_dir_all(&installed).unwrap();
        product_container::pack_content(&module, &installed.join("data.rpak"), false).unwrap();

        let mut bridge = RuntimeContentBridge::new(BTreeMap::new());
        bridge.bind_installed_content(installed.clone());
        let context = (&mut bridge as *mut RuntimeContentBridge).cast();
        let open = |path: &str| {
            let mut bundle = NativeContentBundleHandle::default();
            let mut receipt: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
            let status = unsafe {
                open_container(
                    context,
                    &NativeContentContainerOpenRequest { path: text(path) },
                    &mut bundle,
                    &mut receipt,
                )
            };
            (status == ABI_OK)
                .then_some(bundle)
                .ok_or_else(|| diagnostic_code(receipt))
        };
        open("data.rpak").unwrap();
        open(installed.join("data.rpak").to_str().unwrap()).unwrap();
        let (code, message) = open("music.rpak").unwrap_err();
        assert_eq!(code, "PRODUCT_SOURCE_IO");
        assert!(
            message.contains(installed.join("music.rpak").to_str().unwrap()),
            "{message}"
        );
    }

    /// Reading every file of a container through references, as
    /// `ProductContentBundle.ReadFile` does, keeps nothing once each reference
    /// is released: raw entries are served from the map and take no heap, a
    /// decompressed entry is freed with its reference, and closing the
    /// container unmaps it.
    #[test]
    fn container_reads_keep_nothing_after_their_references_are_released() {
        let directory = tempfile::tempdir().unwrap();
        let module = directory.path().join("module");
        fs::create_dir_all(&module).unwrap();
        for index in 0..8_u32 {
            // Incompressible bytes stay raw; repeated text is stored as zstd.
            let mut state = 0x9e37_79b9_7f4a_7c15_u64 ^ u64::from(index);
            let noise: Vec<u8> = (0..64 * 1024)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    (state >> 32) as u8
                })
                .collect();
            fs::write(module.join(format!("raw-{index}.bin")), noise).unwrap();
            fs::write(
                module.join(format!("text-{index}.json")),
                "[1,2,3],".repeat(8192),
            )
            .unwrap();
        }
        let out = directory.path().join("module.rpak");
        product_container::pack_content(&module, &out, true).unwrap();

        let mut bridge = RuntimeContentBridge::new(BTreeMap::new());
        let context = (&mut bridge as *mut RuntimeContentBridge).cast();
        let mut bundle = NativeContentBundleHandle::default();
        let mut receipt: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        let path = out.to_str().unwrap();
        assert_eq!(
            unsafe {
                open_container(
                    context,
                    &NativeContentContainerOpenRequest { path: text(path) },
                    &mut bundle,
                    &mut receipt,
                )
            },
            ABI_OK
        );
        let entries = bridge.bundles.open[&bundle.value].entries();
        assert_eq!(entries.len(), 16);
        let mut read = Vec::new();
        for (file, _, length) in entries {
            let mut reference = NativeContentReferenceHandle::default();
            let mut receipt: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
            let status = unsafe {
                open_bundle_reference(
                    context,
                    &NativeContentBundleReferenceRequest {
                        bundle,
                        path: text(&file),
                    },
                    &mut reference,
                    &mut receipt,
                )
            };
            assert_eq!(status, ABI_OK);
            let mut bytes = NativeByteResult {
                bytes: std::ptr::null(),
                len: 0,
            };
            let request = NativeContentReadBytesRequest {
                reference,
                offset: 0,
                max_bytes: u32::try_from(length).unwrap(),
            };
            assert_eq!(
                unsafe {
                    super::super::read_bytes(context, &request, &mut bytes, std::ptr::null_mut())
                },
                ABI_OK
            );
            assert_eq!(bytes.len as u64, length);
            let retained = bridge.retained_content(reference).unwrap().bytes;
            read.push((file, format!("{retained:?}"), retained.downgrade()));
            drop(retained);
            assert_eq!(
                unsafe {
                    super::super::destroy_reference(context, reference, std::ptr::null_mut())
                },
                ABI_OK
            );
        }
        for (file, storage, bytes) in &read {
            if file.starts_with("raw-") {
                assert!(storage.contains("mapped"), "{file}: {storage}");
                assert!(
                    bytes.upgrade().is_some(),
                    "{file} is the open container's map"
                );
            } else {
                assert!(storage.contains("heap"), "{file}: {storage}");
                assert!(bytes.upgrade().is_none(), "{file} outlived its reference");
            }
        }
        assert_eq!(
            unsafe { destroy_bundle(context, bundle, std::ptr::null_mut()) },
            ABI_OK
        );
        assert!(read.iter().all(|(_, _, bytes)| bytes.upgrade().is_none()));
    }
}

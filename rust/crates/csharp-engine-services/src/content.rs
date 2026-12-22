//! One Engine-owned immutable catalog of already-admitted product content.

use std::{collections::BTreeMap, ffi::c_void, sync::Arc};

use crate::operation_diagnostics::serve;
use csharp_engine_abi::*;
use sha2::{Digest, Sha256};

use crate::{
    composition::{borrowed_slice, borrowed_utf8},
    CsharpEngineServicesError,
};

mod bundles;
mod portable;
pub use bundles::ProductContentBundles;
pub use product_container::ContentBytes;

/// What names a content body. A staged file, a bundle file and a container
/// entry carry the SHA-256 their inventory states; bytes the product supplies
/// at runtime (`AdmitReference`) have no digest and take a counted id. The
/// running product never hashes a body to make either.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ContentIdentity {
    Stated(NativeContentSha256),
    Made(u64),
}

/// What keys one body (`ContentIdentity::key`): its stated SHA-256, so equal
/// stated bytes share a key, or a supplied body's counted id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ContentKey {
    Stated([u64; 4]),
    Made(u64),
}

impl ContentIdentity {
    /// An identity an inventory states.
    pub(crate) fn stated(digest: &[u8; 32]) -> Self {
        Self::Stated(sha256_words(digest))
    }

    /// A supplied body's identity: unique in this process, never a digest.
    pub(crate) fn made() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self::Made(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }

    pub(crate) fn key(&self) -> ContentKey {
        match self {
            Self::Stated(digest) => {
                ContentKey::Stated([digest.word0, digest.word1, digest.word2, digest.word3])
            }
            Self::Made(id) => ContentKey::Made(*id),
        }
    }

    /// The stated SHA-256, or none for supplied bytes.
    pub(crate) fn sha256(&self) -> Option<NativeContentSha256> {
        match self {
            Self::Stated(digest) => Some(*digest),
            Self::Made(_) => None,
        }
    }

    /// The name renderer, audio and video resources take: `sha256:<hex>`
    /// for a stated body, `engine-content-<n>` for a supplied one.
    pub(crate) fn render_identity(&self) -> String {
        match self {
            Self::Stated(digest) => format!(
                "sha256:{:016x}{:016x}{:016x}{:016x}",
                digest.word0, digest.word1, digest.word2, digest.word3
            ),
            Self::Made(id) => format!("engine-content-{id}"),
        }
    }
}

/// A content file's bytes and identity.
#[derive(Clone)]
pub(crate) struct ContentFile {
    pub(crate) bytes: ContentBytes,
    pub(crate) identity: ContentIdentity,
}

/// Every loose content file a Product staged, by content-root-relative path,
/// with the SHA-256 staging (or the container) states for it.
#[derive(Clone, Default)]
pub struct StagedContent(BTreeMap<String, ContentFile>);

impl StagedContent {
    /// Adds a file with the SHA-256 its inventory states. A file with none
    /// (an entry whose SHA-256 is not hex) takes a counted id and reads out
    /// no digest.
    pub fn insert(&mut self, path: String, bytes: ContentBytes, sha256: Option<[u8; 32]>) {
        let identity = sha256.map_or_else(ContentIdentity::made, |digest| {
            ContentIdentity::stated(&digest)
        });
        self.0.insert(path, ContentFile { bytes, identity });
    }

    /// States each body by hashing it. For tools and tests, which are a
    /// boundary where hashing belongs; a running product's content comes
    /// staged, with its digests.
    pub fn hashing(files: BTreeMap<String, ContentBytes>) -> Self {
        let mut staged = Self::default();
        for (path, bytes) in files {
            let digest: [u8; 32] = Sha256::digest(&bytes).into();
            staged.insert(path, bytes, Some(digest));
        }
        staged
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn get(&self, path: &str) -> Option<&ContentFile> {
        self.0.get(path)
    }

    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }

    /// The files as a dependency snapshot.
    pub(crate) fn files(&self) -> ContentFiles {
        ContentFiles::snapshot(self.0.clone())
    }

    /// The bytes alone, by path.
    pub fn bytes(&self) -> BTreeMap<String, ContentBytes> {
        self.0
            .iter()
            .map(|(path, file)| (path.clone(), file.bytes.clone()))
            .collect()
    }
}

/// A test's stand-in identity: unique, as a supplied body's is.
#[cfg(test)]
impl Default for ContentIdentity {
    fn default() -> Self {
        Self::made()
    }
}

#[cfg(test)]
impl ContentIdentity {
    /// The identity staging would state for `bytes`.
    pub(crate) fn staged(bytes: &[u8]) -> Self {
        Self::stated(&Sha256::digest(bytes).into())
    }
}

#[cfg(test)]
impl StagedContent {
    /// Adds a file stated by hashing it, as staging would.
    pub(crate) fn add(&mut self, path: String, bytes: ContentBytes) {
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        self.insert(path, bytes, Some(digest));
    }
}

#[cfg(test)]
impl From<BTreeMap<String, ContentBytes>> for StagedContent {
    fn from(files: BTreeMap<String, ContentBytes>) -> Self {
        Self::hashing(files)
    }
}

/// The immutable files a source's relative dependencies resolve in: a
/// snapshot, or an open bundle whose bodies are read once, when first used.
#[derive(Clone)]
pub(crate) enum ContentFiles {
    Snapshot(Arc<BTreeMap<String, ContentFile>>),
    Bundle(Arc<bundles::BundleFiles>),
}

impl ContentFiles {
    pub(crate) fn snapshot(files: BTreeMap<String, ContentFile>) -> Self {
        Self::Snapshot(Arc::new(files))
    }

    /// Supplied files, each with its own counted identity.
    pub(crate) fn supplied(files: BTreeMap<String, ContentBytes>) -> Self {
        Self::snapshot(
            files
                .into_iter()
                .map(|(path, bytes)| {
                    let identity = ContentIdentity::made();
                    (path, ContentFile { bytes, identity })
                })
                .collect(),
        )
    }

    /// The file's bytes, or none when there is no such file. A bundle file
    /// that cannot be read refuses, naming the file.
    pub(crate) fn get(
        &self,
        path: &str,
    ) -> Result<Option<ContentBytes>, crate::composition::CsharpEngineServicesError> {
        match self {
            Self::Snapshot(files) => Ok(files.get(path).map(|file| file.bytes.clone())),
            Self::Bundle(files) => files.bytes(path),
        }
    }

    /// The file as admitted content, or none when there is no such file,
    /// with the identity its inventory states (or its supplier's count).
    fn content(
        &self,
        path: &str,
        transient: bool,
    ) -> Result<Option<AdmittedContent>, crate::composition::CsharpEngineServicesError> {
        match self {
            Self::Snapshot(files) => Ok(files.get(path).map(|file| AdmittedContent {
                path: path.to_owned(),
                identity: file.identity,
                bytes: file.bytes.clone(),
                transient,
                files: self.clone(),
            })),
            Self::Bundle(files) => files.content(path),
        }
    }
}

#[derive(Clone)]
struct AdmittedContent {
    path: String,
    identity: ContentIdentity,
    bytes: ContentBytes,
    transient: bool,
    files: ContentFiles,
}

#[derive(Clone)]
pub(crate) struct RetainedContent {
    pub(crate) path: String,
    pub(crate) identity: ContentIdentity,
    pub(crate) bytes: ContentBytes,
    pub(crate) transient: bool,
    /// Immutable dependency context of this source, never other open bundles.
    pub(crate) files: ContentFiles,
}

#[cfg(test)]
impl RetainedContent {
    pub(crate) fn sha256(&self) -> Option<NativeContentSha256> {
        self.identity.sha256()
    }
}

pub(crate) struct RuntimeContentBridge {
    portable: portable::PortableState,
    /// Every loose file by content-relative path: the dependency context of
    /// each catalog entry.
    snapshot: ContentFiles,
    catalog: BTreeMap<String, AdmittedContent>,
    references: BTreeMap<u64, AdmittedContent>,
    /// Backing of the latest borrowed Content result.
    borrowed: crate::operation_diagnostics::BorrowedResult,
    bundles: bundles::BundleState,
    /// Where a relative container path resolves; the process working
    /// directory without one.
    installed: Option<std::path::PathBuf>,
    next_reference: u64,
}

impl RuntimeContentBridge {
    pub(crate) fn new(content: impl Into<StagedContent>) -> Self {
        let content = content.into();
        let files = ContentFiles::snapshot(content.0.clone());
        let catalog = content
            .0
            .into_iter()
            .map(|(path, file)| {
                (
                    path.clone(),
                    AdmittedContent {
                        path,
                        identity: file.identity,
                        bytes: file.bytes,
                        transient: false,
                        files: files.clone(),
                    },
                )
            })
            .collect();
        Self {
            portable: portable::PortableState::default(),
            snapshot: files,
            catalog,
            references: BTreeMap::new(),
            borrowed: Default::default(),
            bundles: bundles::BundleState::default(),
            installed: None,
            next_reference: 1,
        }
    }

    /// Re-admits changed loose files in place: later opens by path read the
    /// new bytes under the SHA-256 the restage stated, in a new dependency
    /// snapshot. Open references keep the content they hold. Returns each
    /// file's path and length.
    pub(crate) fn reload(&mut self, changed: impl Into<StagedContent>) -> Vec<(String, u64)> {
        let changed = changed.into();
        let ContentFiles::Snapshot(previous) = &self.snapshot else {
            unreachable!("loose content is a snapshot");
        };
        let mut files = (**previous).clone();
        files.extend(changed.0.clone());
        self.snapshot = ContentFiles::snapshot(files);
        for content in self.catalog.values_mut() {
            content.files = self.snapshot.clone();
        }
        changed
            .0
            .into_iter()
            .map(|(path, file)| {
                let content = AdmittedContent {
                    path: path.clone(),
                    identity: file.identity,
                    bytes: file.bytes,
                    transient: false,
                    files: self.snapshot.clone(),
                };
                let length = content.bytes.len() as u64;
                self.catalog.insert(path.clone(), content);
                (path, length)
            })
            .collect()
    }

    fn retain(&mut self, content: AdmittedContent) -> NativeContentReferenceHandle {
        let value = self.next_reference;
        self.next_reference += 1;
        self.references.insert(value, content);
        NativeContentReferenceHandle { value }
    }

    /// Engine-internal composition seam for semantic owners. The retained
    /// content handle remains authoritative; callers receive a cheap immutable
    /// clone and never route its bytes through the C# ABI.
    pub(crate) fn retained_bytes(
        &self,
        reference: NativeContentReferenceHandle,
    ) -> Option<ContentBytes> {
        self.references
            .get(&reference.value)
            .map(|content| content.bytes.clone())
    }

    pub(crate) fn retained_content(
        &self,
        reference: NativeContentReferenceHandle,
    ) -> Option<RetainedContent> {
        self.references
            .get(&reference.value)
            .map(|content| RetainedContent {
                path: content.path.clone(),
                identity: content.identity,
                bytes: content.bytes.clone(),
                transient: content.transient,
                files: content.files.clone(),
            })
    }

    /// Ordinary loose content by content-root-relative path; bundles require
    /// a reference so another open collection cannot change path resolution.
    pub(crate) fn retained_path(&self, path: &str) -> Option<RetainedContent> {
        let content = self.catalog.get(path)?;
        Some(RetainedContent {
            path: content.path.clone(),
            identity: content.identity,
            bytes: content.bytes.clone(),
            transient: content.transient,
            files: content.files.clone(),
        })
    }

    fn read_info(
        &mut self,
        reference: NativeContentReferenceHandle,
    ) -> Result<NativeContentReferenceInfoResult, CsharpEngineServicesError> {
        let content = self.reference(reference)?;
        let entry = (
            content.path.clone(),
            content.identity.sha256(),
            content.bytes.len() as u64,
        );
        Ok(self.retain_info(vec![entry]))
    }

    /// Borrows each entry's readout. An entry with no digest (supplied
    /// bytes) reports `has_sha256` false and zero words.
    fn retain_info(
        &mut self,
        entries: Vec<(String, Option<NativeContentSha256>, u64)>,
    ) -> NativeContentReferenceInfoResult {
        let paths: Vec<String> = entries.iter().map(|entry| entry.0.clone()).collect();
        let references = paths
            .iter()
            .zip(entries)
            .map(
                |(path, (_, sha256, byte_length))| NativeContentReferenceInfo {
                    path: NativeUtf8Slice {
                        bytes: path.as_ptr(),
                        len: path.len(),
                    },
                    has_sha256: sha256.is_some(),
                    sha256: sha256.unwrap_or_default(),
                    byte_length,
                },
            )
            .collect::<Vec<_>>();
        let result = NativeContentReferenceInfoResult {
            references: references.as_ptr(),
            references_len: references.len(),
        };
        self.borrowed.hold((paths, references));
        result
    }

    pub(crate) fn bind_bundles(&mut self, bundles: ProductContentBundles) {
        self.bundles.source = bundles;
    }

    pub(crate) fn bind_installed_content(&mut self, directory: std::path::PathBuf) {
        self.installed = Some(directory);
    }

    /// The bytes from the request's offset, at most as many as it asks for.
    fn read_bytes(
        &self,
        request: NativeContentReadBytesRequest,
    ) -> Result<NativeByteResult, CsharpEngineServicesError> {
        let content = self.reference(request.reference)?;
        let rest = usize::try_from(request.offset)
            .ok()
            .and_then(|offset| content.bytes.get(offset..))
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_CONTENT_RANGE",
                    format!(
                        "`{}` holds {} bytes and has none from {}",
                        content.path,
                        content.bytes.len(),
                        request.offset
                    ),
                )
            })?;
        // The reference stays retained until a later call closes it, so the
        // result borrows its bytes directly.
        Ok(NativeByteResult {
            bytes: rest.as_ptr(),
            len: usize::try_from(request.max_bytes)
                .unwrap_or(usize::MAX)
                .min(rest.len()),
        })
    }

    fn reference(
        &self,
        reference: NativeContentReferenceHandle,
    ) -> Result<&AdmittedContent, CsharpEngineServicesError> {
        self.references
            .get(&reference.value)
            .ok_or_else(|| not_live("reference"))
    }
}

fn not_live(what: &str) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new(
        "CSHARP_CONTENT_HANDLE",
        format!("the content {what} is not live"),
    )
}

fn missing(message: String) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new("CSHARP_CONTENT_MISSING", message)
}

pub(crate) fn api(bridge: &mut RuntimeContentBridge) -> NativeContentApi {
    NativeContentApi {
        load_portable_asset: portable::load,
        destroy_portable_asset: portable::destroy,
        read_portable_asset: portable::read,
        open_portable_asset_member: portable::open_member,
        context: (bridge as *mut RuntimeContentBridge).cast(),
        list_bundles: bundles::list_bundles,
        open_bundle: bundles::open_bundle,
        open_container: bundles::open_container,
        pack_container: bundles::pack_container,
        read_bundle_identity: bundles::read_bundle_identity,
        destroy_bundle: bundles::destroy_bundle,
        read_bundle_files: bundles::read_bundle_files,
        open_bundle_reference: bundles::open_bundle_reference,
        admit_reference,
        open_reference,
        resolve_reference,
        destroy_reference,
        read_reference_info,
        read_bytes,
    }
}

/// Admission owns the only copy across the ABI. Normal decoders validate their
/// format when a resource is opened; no GLB/schema policy lives in Content.
/// The product's paths only key the source's dependency files: a dependency
/// is found by the exact path its source resolves, and a repeated path keeps
/// its last bytes.
pub(crate) unsafe extern "C" fn admit_reference(
    context: *mut c_void,
    request: *const NativeContentAdmissionRequest,
    result: *mut NativeContentReferenceHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeContentBridge| {
            let request = &*request;
            let read_file = |path: NativeUtf8Slice, bytes: NativeByteSlice| {
                let path = borrowed_utf8(path.bytes, path.len, "content path")?;
                let bytes = borrowed_slice(bytes.bytes, bytes.len, "content bytes")?;
                Ok::<_, CsharpEngineServicesError>((path.to_owned(), ContentBytes::from(bytes)))
            };
            let (path, bytes) = read_file(request.path, request.bytes)?;
            let mut files = BTreeMap::from([(path.clone(), bytes.clone())]);
            for dependency in borrowed_slice(
                request.dependencies,
                request.dependencies_len,
                "content dependencies",
            )? {
                let (path, bytes) = read_file(dependency.path, dependency.bytes)?;
                files.insert(path, bytes);
            }
            // Supplied bytes have no stated digest: each file takes a counted id.
            let files = ContentFiles::supplied(files);
            let ContentFiles::Snapshot(supplied) = &files else {
                unreachable!("supplied files are a snapshot");
            };
            Ok::<_, CsharpEngineServicesError>(bridge.retain(AdmittedContent {
                identity: supplied[&path].identity,
                path,
                bytes,
                transient: true,
                files,
            }))
        },
    )
}

unsafe extern "C" fn open_reference(
    context: *mut c_void,
    request: *const NativeContentOpenRequest,
    result: *mut NativeContentReferenceHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeContentBridge| {
            let path = borrowed_utf8((*request).path.bytes, (*request).path.len, "content path")?;
            let content = bridge.catalog.get(path).cloned();
            content
                .map(|content| bridge.retain(content))
                .ok_or_else(|| missing(format!("the product's content has no file `{path}`")))
        },
    )
}

unsafe extern "C" fn resolve_reference(
    context: *mut c_void,
    request: *const NativeContentResolveRequest,
    result: *mut NativeContentReferenceHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeContentBridge| {
            let request = &*request;
            let path = borrowed_utf8(request.path.bytes, request.path.len, "content path")?;
            let loose = bridge
                .catalog
                .get(path)
                .filter(|content| content.identity.sha256() == Some(request.sha256))
                .cloned();
            let content = match loose {
                Some(content) => Some(content),
                None => bridge.bundles.resolve(path, request.sha256)?,
            };
            content
            .map(|content| bridge.retain(content))
            .ok_or_else(|| {
                missing(format!(
                    "neither the product's content nor an open bundle has `{path}` with that SHA-256"
                ))
            })
        },
    )
}

unsafe extern "C" fn destroy_reference(
    context: *mut c_void,
    reference: NativeContentReferenceHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeContentBridge| {
            bridge
                .references
                .remove(&reference.value)
                .map(drop)
                .ok_or_else(|| not_live("reference"))
        },
    )
}

unsafe extern "C" fn read_reference_info(
    context: *mut c_void,
    reference: NativeContentReferenceHandle,
    result: *mut NativeContentReferenceInfoResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeContentBridge| bridge.read_info(reference),
    )
}

unsafe extern "C" fn read_bytes(
    context: *mut c_void,
    request: *const NativeContentReadBytesRequest,
    result: *mut NativeByteResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeContentBridge| bridge.read_bytes(*request),
    )
}

fn sha256_words(digest: &[u8]) -> NativeContentSha256 {
    let word =
        |start| u64::from_be_bytes(digest[start..start + 8].try_into().expect("SHA-256 word"));
    NativeContentSha256 {
        word0: word(0),
        word1: word(8),
        word2: word(16),
        word3: word(24),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::composition::ABI_OK;

    /// A digest staging never computed from these bytes: reading it back
    /// shows the runtime took it as written and hashed nothing.
    const STATED: [u8; 32] = [7; 32];

    #[test]
    fn staged_content_reads_out_the_digest_staging_stated() {
        let mut staged = StagedContent::default();
        staged.insert(
            "used.bin".to_owned(),
            crate::ContentBytes::from(&b"first body"[..]),
            Some(STATED),
        );
        let mut bridge = RuntimeContentBridge::new(staged);
        let first = bridge.retain(bridge.catalog["used.bin"].clone());
        let second = bridge.retain(bridge.catalog["used.bin"].clone());
        let stated = Some(sha256_words(&STATED));
        assert_eq!(bridge.retained_content(first).unwrap().sha256(), stated);
        assert_eq!(bridge.retained_content(second).unwrap().sha256(), stated);
        assert_eq!(bridge.retained_path("used.bin").unwrap().sha256(), stated);
        let info = bridge.read_info(first).unwrap();
        let info = unsafe { &*info.references };
        assert!(info.has_sha256);
        assert_eq!(Some(info.sha256), stated);
    }

    #[test]
    fn supplied_bytes_read_out_no_digest() {
        let mut bridge = RuntimeContentBridge::new(StagedContent::default());
        let files = ContentFiles::supplied(BTreeMap::from([(
            "made.png".to_owned(),
            crate::ContentBytes::from(&b"generated"[..]),
        )]));
        let content = files.content("made.png", true).unwrap().unwrap();
        assert!(matches!(content.identity, ContentIdentity::Made(_)));
        let reference = bridge.retain(content);
        let info = bridge.read_info(reference).unwrap();
        let info = unsafe { &*info.references };
        assert!(!info.has_sha256);
        assert_eq!(info.sha256, NativeContentSha256::default());
        assert_eq!(info.byte_length, 9);
    }

    #[test]
    fn live_admission_copies_private_dependencies_and_releases_ownership() {
        let mut bridge = RuntimeContentBridge::new(BTreeMap::new());
        let context = (&mut bridge as *mut RuntimeContentBridge).cast();
        let text = |s: &str| NativeUtf8Slice {
            bytes: s.as_ptr(),
            len: s.len(),
        };
        let mut source = [1, 2, 3];
        let dependency = [4, 5];
        let files = [NativeContentSourceFile {
            path: text("model/texture.png"),
            bytes: NativeByteSlice {
                bytes: dependency.as_ptr(),
                len: dependency.len(),
            },
        }];
        let request = NativeContentAdmissionRequest {
            path: text("model/scene.glb"),
            bytes: NativeByteSlice {
                bytes: source.as_ptr(),
                len: source.len(),
            },
            dependencies: files.as_ptr(),
            dependencies_len: files.len(),
        };
        let mut handle = NativeContentReferenceHandle::default();
        assert_eq!(
            unsafe { admit_reference(context, &request, &mut handle, std::ptr::null_mut()) },
            ABI_OK
        );
        source[0] = 99;
        assert_eq!(source, [99, 2, 3]);
        let retained = bridge.retained_content(handle).unwrap();
        assert_eq!(&*retained.bytes, &[1, 2, 3]);
        assert_eq!(
            &*retained.files.get("model/texture.png").unwrap().unwrap(),
            &[4, 5]
        );
        assert!(retained.transient);
        assert!(bridge.catalog.is_empty());
        let weak = retained.bytes.downgrade();
        drop(retained);
        assert_eq!(
            unsafe { destroy_reference(context, handle, std::ptr::null_mut()) },
            ABI_OK
        );
        assert!(weak.upgrade().is_none());
        assert!(bridge.retained_content(handle).is_none());
    }

    #[test]
    fn live_admission_keys_dependencies_by_the_products_exact_paths() {
        let mut bridge = RuntimeContentBridge::new(BTreeMap::new());
        let context = (&mut bridge as *mut RuntimeContentBridge).cast();
        let text = |s: &str| NativeUtf8Slice {
            bytes: s.as_ptr(),
            len: s.len(),
        };
        let bytes = |b: &[u8]| NativeByteSlice {
            bytes: b.as_ptr(),
            len: b.len(),
        };
        let files = [
            NativeContentSourceFile {
                path: text("../shared/texture.png"),
                bytes: bytes(&[1]),
            },
            NativeContentSourceFile {
                path: text("../shared/texture.png"),
                bytes: bytes(&[2]),
            },
        ];
        let request = NativeContentAdmissionRequest {
            path: text("/models/scene.glb"),
            bytes: bytes(&[9]),
            dependencies: files.as_ptr(),
            dependencies_len: files.len(),
        };
        let mut handle = NativeContentReferenceHandle::default();
        assert_eq!(
            unsafe { admit_reference(context, &request, &mut handle, std::ptr::null_mut()) },
            ABI_OK
        );
        let retained = bridge.retained_content(handle).unwrap();
        assert_eq!(retained.path, "/models/scene.glb");
        assert_eq!(
            &*retained
                .files
                .get("../shared/texture.png")
                .unwrap()
                .unwrap(),
            &[2],
            "a repeated path keeps its last bytes"
        );
        assert!(retained.files.get("shared/texture.png").unwrap().is_none());
    }

    #[test]
    fn byte_result_borrows_large_and_empty_ranges() {
        let body = crate::ContentBytes::from(vec![7; 1024 * 1024 + 13]);
        let mut bridge =
            RuntimeContentBridge::new(BTreeMap::from([("large".to_owned(), body.clone())]));
        let handle = bridge.retain(bridge.catalog["large"].clone());
        let backing = bridge
            .read_bytes(NativeContentReadBytesRequest {
                reference: handle,
                offset: 0,
                max_bytes: u32::MAX,
            })
            .unwrap();
        assert_eq!(backing.bytes, body.as_ptr());
        assert_eq!(backing.len, body.len());
        let empty = bridge
            .read_bytes(NativeContentReadBytesRequest {
                reference: handle,
                offset: body.len() as u64,
                max_bytes: 1,
            })
            .unwrap();
        assert_eq!(empty.len, 0);
        assert!(bridge
            .read_bytes(NativeContentReadBytesRequest {
                reference: handle,
                offset: body.len() as u64 + 1,
                max_bytes: 1,
            })
            .is_err());
    }

    #[test]
    fn resolves_only_the_exact_persistable_path_and_hash() {
        let mut catalog = BTreeMap::new();
        catalog.insert(
            "state.bin".to_owned(),
            crate::ContentBytes::from(&b"persisted content"[..]),
        );
        let mut bridge = RuntimeContentBridge::new(catalog);
        let context = (&mut bridge as *mut RuntimeContentBridge).cast();
        let path = b"state.bin";
        let mut reference = NativeContentReferenceHandle::default();
        assert_eq!(
            unsafe {
                open_reference(
                    context,
                    &NativeContentOpenRequest {
                        path: NativeUtf8Slice {
                            bytes: path.as_ptr(),
                            len: path.len(),
                        },
                    },
                    &mut reference,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut info = NativeContentReferenceInfoResult {
            references: std::ptr::null(),
            references_len: 0,
        };
        assert_eq!(
            unsafe { read_reference_info(context, reference, &mut info, std::ptr::null_mut()) },
            ABI_OK
        );
        assert_eq!(info.references_len, 1);
        let identity = unsafe { (*info.references).sha256 };
        let mut reopened = NativeContentReferenceHandle::default();
        assert_eq!(
            unsafe {
                resolve_reference(
                    context,
                    &NativeContentResolveRequest {
                        path: NativeUtf8Slice {
                            bytes: path.as_ptr(),
                            len: path.len(),
                        },
                        sha256: identity,
                    },
                    &mut reopened,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut wrong = identity;
        wrong.word3 ^= 1;
        assert_eq!(
            unsafe {
                resolve_reference(
                    context,
                    &NativeContentResolveRequest {
                        path: NativeUtf8Slice {
                            bytes: path.as_ptr(),
                            len: path.len(),
                        },
                        sha256: wrong,
                    },
                    &mut NativeContentReferenceHandle::default(),
                    std::ptr::null_mut(),
                )
            },
            0
        );
        let mut bytes = NativeByteResult {
            bytes: std::ptr::null(),
            len: 0,
        };
        assert_eq!(
            unsafe {
                read_bytes(
                    context,
                    &NativeContentReadBytesRequest {
                        reference: reopened,
                        offset: 2,
                        max_bytes: 4,
                    },
                    &mut bytes,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            bytes.bytes,
            bridge.references[&reopened.value].bytes[2..].as_ptr()
        );
        assert_eq!(
            unsafe { destroy_reference(context, reference, std::ptr::null_mut()) },
            ABI_OK
        );
        assert_eq!(
            unsafe { destroy_reference(context, reopened, std::ptr::null_mut()) },
            ABI_OK
        );
        bridge.catalog.clear();
        assert_eq!(
            unsafe { std::slice::from_raw_parts(bytes.bytes, bytes.len) },
            b"rsis"
        );
    }

    #[test]
    fn a_reloaded_file_opens_with_new_bytes_while_old_references_keep_theirs() {
        let files = BTreeMap::from([
            (
                "tuning.json".to_owned(),
                crate::ContentBytes::from(&b"{\"a\":1}"[..]),
            ),
            (
                "other.json".to_owned(),
                crate::ContentBytes::from(&b"[]"[..]),
            ),
        ]);
        let mut bridge = RuntimeContentBridge::new(files);
        let before = bridge.retain(bridge.catalog["tuning.json"].clone());
        let mut restaged = StagedContent::default();
        restaged.insert(
            "tuning.json".to_owned(),
            crate::ContentBytes::from(&b"{\"a\":2}"[..]),
            Some(STATED),
        );
        let changed = bridge.reload(restaged);
        assert_eq!(changed, [("tuning.json".to_owned(), 7)]);
        // The restage's digest, taken as written.
        let sha = Some(sha256_words(&STATED));
        assert_eq!(
            bridge.references[&before.value].bytes.as_ref(),
            b"{\"a\":1}"
        );
        let after = bridge.retained_path("tuning.json").unwrap();
        assert_eq!(after.bytes.as_ref(), b"{\"a\":2}");
        assert_eq!(after.sha256(), sha);
        let other = bridge.retained_path("other.json").unwrap();
        assert_eq!(
            other.files.get("tuning.json").unwrap().unwrap().as_ref(),
            b"{\"a\":2}",
            "dependencies resolve in the new snapshot"
        );
    }
}

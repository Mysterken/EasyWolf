//! The GPU driver's compiled pipelines, kept between runs: compiling them is the slow part of a
//! renderer's start on some drivers.
//!
//! One file per adapter, `<cache>/easywolf/pipelines/<adapter key>.bin`. Its header names what the
//! data was compiled by and from (adapter, driver, `EasyWolf` version and shader sources) and the
//! digest of the data itself; a file that does not match is ignored and overwritten. Only adapters
//! with [`wgpu::Features::PIPELINE_CACHE`] (Vulkan) keep one; on the others nothing is read or
//! written. No failure here stops the game: it only compiles its pipelines again.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::thread::{self, JoinHandle};

use sha2::{Digest, Sha256};
use wolf_render::gpu::{block_on, shaders};

use crate::templates::{CacheOs, user_cache_dir};

/// Every WGSL source a pipeline of the player is compiled from.
const SHADER_SOURCES: [&str; 5] = [
    shaders::QUAD,
    shaders::QUAD_YUV,
    shaders::EFFECT,
    include_str!("display.wgsl"),
    include_str!("overlay.wgsl"),
];

/// [`hash_sources`] of [`SHADER_SOURCES`], computed by the compiler.
const SHADER_HASH: u64 = hash_sources(&SHADER_SOURCES);

/// The first bytes of a cache file; the digit is the version of the layout after them.
const MAGIC: &[u8; 8] = b"EWPSO1\0\0";

/// The bytes of a SHA-256 digest.
const DIGEST: usize = 32;

/// The bytes before the data: the magic, the key's digest and the data's.
const HEADER: usize = MAGIC.len() + 2 * DIGEST;

/// The largest file read back; a driver's cache of a dozen pipelines is far smaller.
const FILE_MAX: u64 = 64 * 1024 * 1024;

/// The 64-bit FNV-1a hash of `sources`, each preceded by its length so that text moved from one
/// source to the next changes it.
const fn hash_sources(sources: &[&str]) -> u64 {
    const fn mix(hash: u64, bytes: &[u8]) -> u64 {
        let mut hash = hash;
        let mut at = 0;
        while at < bytes.len() {
            hash = (hash ^ bytes[at] as u64).wrapping_mul(0x0000_0100_0000_01b3);
            at += 1;
        }
        hash
    }
    let mut hash = 0xcbf2_9ce4_8422_2325;
    let mut at = 0;
    while at < sources.len() {
        hash = mix(hash, &(sources[at].len() as u64).to_le_bytes());
        hash = mix(hash, sources[at].as_bytes());
        at += 1;
    }
    hash
}

/// Which file a cache is kept in, and what its contents must have been made by and from.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CacheKey {
    /// One per adapter, so that a machine with two GPUs keeps both, and an update of the driver
    /// or of `EasyWolf` overwrites its file instead of leaving it behind.
    file_name: String,
    digest: [u8; DIGEST],
}

/// The key of `adapter`'s cache for the shaders hashed `shader_hash`; `None` for a backend that
/// keeps no pipeline cache.
fn cache_key(adapter: &wgpu::AdapterInfo, shader_hash: u64) -> Option<CacheKey> {
    let adapter_key = wgpu::util::pipeline_cache_key(adapter)?;
    let mut sha = Sha256::new();
    for part in [
        adapter_key.as_str(),
        &adapter.driver,
        &adapter.driver_info,
        env!("CARGO_PKG_VERSION"),
    ] {
        sha.update(part.as_bytes());
        sha.update([0]);
    }
    sha.update(shader_hash.to_le_bytes());
    Some(CacheKey {
        file_name: format!("{adapter_key}.bin"),
        digest: sha.finalize().into(),
    })
}

fn digest_of(data: &[u8]) -> [u8; DIGEST] {
    Sha256::digest(data).into()
}

/// The data of the cache file at `path`, when it is whole and was stored under `key`; `None` for a
/// missing, truncated, damaged or outdated one.
fn load(path: &Path, key: &[u8; DIGEST]) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(FILE_MAX + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > FILE_MAX || bytes.len() <= HEADER {
        return None;
    }
    let data = bytes.split_off(HEADER);
    let (magic, digests) = bytes.split_at(MAGIC.len());
    let (stored_key, stored_data) = digests.split_at(DIGEST);
    (magic == MAGIC && stored_key == key && stored_data == digest_of(&data)).then_some(data)
}

/// Writes `data` under `key` to `path`, through a temporary file renamed over it: a reader, or a
/// run cut short, sees the old file or the new one, never a part of one.
fn store(path: &Path, key: &[u8; DIGEST], data: &[u8]) -> io::Result<()> {
    let folder = path
        .parent()
        .ok_or_else(|| io::Error::other("the cache file has no folder"))?;
    std::fs::create_dir_all(folder)?;
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(MAGIC)?;
    file.write_all(key)?;
    file.write_all(&digest_of(data))?;
    file.write_all(data)?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// A cache of `device` starting from `data`, or empty without it; `None` when the device refuses
/// to make one. `data` must be what [`load`] returned.
#[allow(unsafe_code)]
fn create_cache(device: &wgpu::Device, data: Option<&[u8]>) -> Option<wgpu::PipelineCache> {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    // SAFETY: `create_pipeline_cache` requires `data`, when given, to be bytes that
    // `PipelineCache::get_data` returned. The only bytes passed here come from `load`, which
    // accepts a file only when its header names this adapter, driver, `EasyWolf` version and
    // shader set and the SHA-256 of its data matches the one `store` wrote beside it, so a
    // truncated, damaged, outdated or unrelated file never reaches the driver. `fallback: true`
    // makes wgpu start empty from data it will not use. The digest is no defence against someone
    // rewriting the file on purpose: it sits in the player's own cache folder, and whoever can
    // write there already runs code as the player.
    let cache = unsafe {
        device.create_pipeline_cache(&wgpu::PipelineCacheDescriptor {
            label: Some("wolf-desktop pipelines"),
            data,
            fallback: true,
        })
    };
    match block_on(scope.pop()) {
        Some(error) => {
            log::warn!("no pipeline cache: {error}");
            None
        }
        None => Some(cache),
    }
}

/// The pipeline cache of a device and the file it is kept in between runs.
#[derive(Debug)]
pub struct PipelineCacheFile {
    cache: wgpu::PipelineCache,
    path: PathBuf,
    key: [u8; DIGEST],
    /// The digest of the data the file holds, or is being written with.
    saved: Option<[u8; DIGEST]>,
    /// The thread writing the file; it answers whether the write succeeded.
    writer: Option<JoinHandle<bool>>,
}

impl PipelineCacheFile {
    /// The cache of `device` (on `adapter`) kept in the player's cache folder; `None` where the
    /// adapter keeps none or the system names no cache folder.
    pub fn open_default(device: &wgpu::Device, adapter: &wgpu::AdapterInfo) -> Option<Self> {
        let env = |name: &str| std::env::var(name).ok();
        let folder = user_cache_dir(CacheOs::current(), &env)?.join("pipelines");
        Self::open(device, adapter, &folder)
    }

    /// [`Self::open_default`] with the file in `folder`. `None` when `device` was made without
    /// [`wgpu::Features::PIPELINE_CACHE`].
    fn open(device: &wgpu::Device, adapter: &wgpu::AdapterInfo, folder: &Path) -> Option<Self> {
        if !device.features().contains(wgpu::Features::PIPELINE_CACHE) {
            return None;
        }
        let key = cache_key(adapter, SHADER_HASH)?;
        let path = folder.join(&key.file_name);
        let data = load(&path, &key.digest);
        let saved = data.as_deref().map(digest_of);
        Some(Self {
            cache: create_cache(device, data.as_deref())?,
            path,
            key: key.digest,
            saved,
            writer: None,
        })
    }

    /// The cache to compile pipelines through.
    pub const fn cache(&self) -> &wgpu::PipelineCache {
        &self.cache
    }

    /// Writes the cache's data to the file on a thread of its own, unless the file already holds
    /// it. Dropping this waits for that thread.
    pub fn save(&mut self) {
        if let Some(data) = self.cache.get_data() {
            self.save_data(data);
        }
    }

    fn save_data(&mut self, data: Vec<u8>) {
        self.wait();
        let digest = digest_of(&data);
        if data.is_empty() || self.saved == Some(digest) {
            return;
        }
        let (path, key) = (self.path.clone(), self.key);
        let writer = thread::Builder::new()
            .name("wolf-pipeline-cache".into())
            .spawn(move || match store(&path, &key, &data) {
                Ok(()) => true,
                Err(error) => {
                    log::warn!("could not keep the pipeline cache: {error}");
                    false
                }
            });
        match writer {
            Ok(writer) => {
                self.writer = Some(writer);
                self.saved = Some(digest);
            }
            Err(error) => log::warn!("could not keep the pipeline cache: {error}"),
        }
    }

    /// Waits for the write in progress; after a failed one the next save writes again.
    fn wait(&mut self) {
        if let Some(writer) = self.writer.take()
            && !writer.join().unwrap_or(false)
        {
            self.saved = None;
        }
    }
}

impl Drop for PipelineCacheFile {
    fn drop(&mut self) {
        self.wait();
    }
}

#[cfg(test)]
mod tests {
    use wolf_render::Color;
    use wolf_render::gpu::draw_list::{DrawList, Effect, Paint, Source};
    use wolf_render::gpu::{GpuRenderer, TextureKey};

    use super::*;

    fn vulkan_adapter() -> wgpu::AdapterInfo {
        let mut info = wgpu::AdapterInfo::new(wgpu::DeviceType::DiscreteGpu, wgpu::Backend::Vulkan);
        info.vendor = 0x10de;
        info.device = 0x2684;
        info.driver = "driver".into();
        info.driver_info = "560.1".into();
        info
    }

    #[test]
    fn the_key_changes_with_the_adapter_the_driver_and_the_shaders() {
        let key = cache_key(&vulkan_adapter(), 1).unwrap();
        assert_eq!(cache_key(&vulkan_adapter(), 1), Some(key.clone()));

        let mut other_gpu = vulkan_adapter();
        other_gpu.device += 1;
        let other = cache_key(&other_gpu, 1).unwrap();
        assert_ne!(
            other.file_name, key.file_name,
            "each GPU keeps its own file"
        );
        assert_ne!(other.digest, key.digest);

        let mut updated = vulkan_adapter();
        updated.driver_info = "561.0".into();
        let updated = cache_key(&updated, 1).unwrap();
        assert_eq!(updated.file_name, key.file_name, "the old file is reused");
        assert_ne!(updated.digest, key.digest);

        let mut other_driver = vulkan_adapter();
        other_driver.driver = "another".into();
        assert_ne!(cache_key(&other_driver, 1).unwrap().digest, key.digest);
        assert_ne!(cache_key(&vulkan_adapter(), 2).unwrap().digest, key.digest);

        let gl = wgpu::AdapterInfo::new(wgpu::DeviceType::DiscreteGpu, wgpu::Backend::Gl);
        assert_eq!(cache_key(&gl, 1), None, "only Vulkan keeps a cache");
    }

    #[test]
    fn the_shader_hash_follows_every_source_and_where_it_ends() {
        assert_eq!(hash_sources(&["ab", "c"]), hash_sources(&["ab", "c"]));
        assert_ne!(hash_sources(&["ab", "c"]), hash_sources(&["a", "bc"]));
        assert_ne!(hash_sources(&["ab", "c"]), hash_sources(&["ab", "d"]));
        for changed in 0..SHADER_SOURCES.len() {
            let mut sources = SHADER_SOURCES;
            sources[changed] = "";
            assert_ne!(hash_sources(&sources), SHADER_HASH);
        }
    }

    #[test]
    fn a_stored_cache_is_read_back_and_replaced_whole() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("pipelines").join("adapter.bin");
        let key = [7; DIGEST];
        assert_eq!(load(&path, &key), None, "no file yet");

        store(&path, &key, b"first").unwrap();
        assert_eq!(load(&path, &key).as_deref(), Some(&b"first"[..]));
        store(&path, &key, b"second, longer").unwrap();
        assert_eq!(load(&path, &key).as_deref(), Some(&b"second, longer"[..]));
        let left: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left, ["adapter.bin"], "no temporary file is left");
    }

    #[test]
    fn a_damaged_truncated_or_outdated_file_is_ignored() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("adapter.bin");
        let key = [7; DIGEST];
        store(&path, &key, b"compiled pipelines").unwrap();
        let whole = std::fs::read(&path).unwrap();

        assert_eq!(load(&path, &[8; DIGEST]), None, "made by something else");
        for length in [0, 3, MAGIC.len(), HEADER, whole.len() - 1] {
            std::fs::write(&path, &whole[..length]).unwrap();
            assert_eq!(load(&path, &key), None, "cut to {length} bytes");
        }
        for at in [
            0,
            MAGIC.len(),
            MAGIC.len() + DIGEST,
            HEADER,
            whole.len() - 1,
        ] {
            let mut damaged = whole.clone();
            damaged[at] ^= 1;
            std::fs::write(&path, damaged).unwrap();
            assert_eq!(load(&path, &key), None, "byte {at} changed");
        }
    }

    /// A Vulkan device with the pipeline cache feature, or `None` (with a line saying so) on a
    /// machine without one.
    fn caching_device() -> Option<(wgpu::Device, wgpu::Queue, wgpu::AdapterInfo)> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::VULKAN;
        let instance = wgpu::Instance::new(descriptor);
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .ok()
            .filter(|adapter| adapter.features().contains(wgpu::Features::PIPELINE_CACHE));
        let Some(adapter) = adapter else {
            eprintln!("no adapter with a pipeline cache: skipping");
            return None;
        };
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: wgpu::Features::PIPELINE_CACHE,
            ..Default::default()
        }))
        .ok()?;
        Some((device, queue, adapter.get_info()))
    }

    /// A frame drawing with a quad pipeline and an effect pipeline, with every pipeline built.
    fn drawn(renderer: &mut GpuRenderer) -> Vec<Color> {
        let texels = [Color::rgb(200, 40, 90); 4];
        let mut list = DrawList::new(Color::rgb(10, 20, 30));
        let source = Source::Rgba {
            size: (2, 2),
            pixels: &texels,
        };
        let texture = list.register(TextureKey::stable(1, 1, 0), source);
        let cell = wolf_render::Rect {
            x: 0,
            y: 0,
            width: 2,
            height: 2,
        };
        list.stretch(texture, cell, (1, 1), (6, 6), Paint::with_opacity(255));
        list.effect(Effect::Flash {
            color: [255, 255, 255],
            alpha: 40,
        });
        while !renderer.warm_next_pipeline() {}
        renderer.render(&list, (8, 8));
        renderer.read_back().unwrap().pixels
    }

    #[test]
    fn a_renderer_with_a_cache_draws_the_same_and_the_cache_comes_back() {
        let Some((device, queue, adapter)) = caching_device() else {
            return;
        };
        let folder = tempfile::tempdir().unwrap();
        let plain = drawn(&mut GpuRenderer::new(&device, &queue));

        let mut file = PipelineCacheFile::open(&device, &adapter, folder.path()).unwrap();
        assert_eq!(file.saved, None);
        let mut cached = GpuRenderer::new_with_cache(&device, &queue, Some(file.cache().clone()));
        assert_eq!(drawn(&mut cached), plain);
        file.save();
        drop(file);

        let file = PipelineCacheFile::open(&device, &adapter, folder.path()).unwrap();
        assert!(file.saved.is_some(), "the second run starts from the first");
        let mut again = GpuRenderer::new_with_cache(&device, &queue, Some(file.cache().clone()));
        assert_eq!(drawn(&mut again), plain);
        let mut none = GpuRenderer::new_with_cache(&device, &queue, None);
        assert_eq!(drawn(&mut none), plain);
    }

    #[test]
    fn a_corrupt_file_starts_an_empty_cache_and_is_overwritten() {
        let Some((device, _queue, adapter)) = caching_device() else {
            return;
        };
        let folder = tempfile::tempdir().unwrap();
        let key = cache_key(&adapter, SHADER_HASH).unwrap();
        let path = folder.path().join(&key.file_name);
        std::fs::write(&path, vec![0xa5; 4096]).unwrap();

        let mut file = PipelineCacheFile::open(&device, &adapter, folder.path()).unwrap();
        assert_eq!(file.saved, None);
        file.save_data(b"new data".to_vec());
        drop(file);
        assert_eq!(load(&path, &key.digest).as_deref(), Some(&b"new data"[..]));
    }

    #[test]
    fn unchanged_data_is_not_written_again_and_a_failed_write_is_retried() {
        let Some((device, _queue, adapter)) = caching_device() else {
            return;
        };
        let folder = tempfile::tempdir().unwrap();
        let mut file = PipelineCacheFile::open(&device, &adapter, folder.path()).unwrap();
        file.save_data(b"data".to_vec());
        file.wait();
        std::fs::remove_file(&file.path).unwrap();
        file.save_data(b"data".to_vec());
        assert!(file.writer.is_none(), "the same bytes are left alone");

        // A folder where the file goes: the rename fails.
        std::fs::create_dir_all(file.path.join("in the way")).unwrap();
        file.save_data(b"more data".to_vec());
        file.wait();
        assert_eq!(file.saved, None);
    }

    #[test]
    fn a_device_without_the_feature_keeps_no_cache() {
        let Some((device, _queue)) = wolf_render::gpu::headless_device() else {
            eprintln!("no adapter: skipping");
            return;
        };
        let folder = tempfile::tempdir().unwrap();
        assert!(PipelineCacheFile::open(&device, &vulkan_adapter(), folder.path()).is_none());
    }
}

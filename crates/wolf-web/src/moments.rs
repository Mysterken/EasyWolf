//! The files of "Save anywhere" in a page: held in memory, where the engine reads and writes
//! them, and kept across visits in the browser's cache, one cache for each game.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io;
use std::rc::Rc;

use js_sys::{Array, Reflect, Uint8Array};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{Cache, CacheStorage, Request, Response};
use wolf_host::moments::MomentFiles;

/// Starts the name of a game's cache of moments; not the streamed archives' prefix, whose old
/// caches are deleted.
const CACHE_PREFIX: &str = "easywolf-moments:";
/// The path a moment is stored under, before its file name.
const KEY_PREFIX: &str = "/easywolf-moments/";

/// The moments of one game.
#[derive(Debug, Clone, Default)]
pub struct WebMoments {
    files: Rc<RefCell<BTreeMap<String, Vec<u8>>>>,
    cache: Rc<RefCell<Option<Cache>>>,
}

impl WebMoments {
    /// The moments of the game titled `title`, read back from the browser's cache as the game
    /// starts; `None` where the browser has none (a page that is not served securely).
    pub fn open(title: &str) -> Option<Self> {
        let window = web_sys::window()?;
        let caches: CacheStorage = Reflect::get(&window, &"caches".into())
            .ok()
            .filter(|caches| !caches.is_undefined() && !caches.is_null())?
            .dyn_into()
            .ok()?;
        let moments = Self::default();
        let loading = moments.clone();
        let name = format!("{CACHE_PREFIX}{title}");
        spawn_local(async move {
            if loading.load(&caches, &name).await.is_none() {
                crate::audio::warn("the browser keeps no moments; they last until the page closes");
            }
        });
        Some(moments)
    }

    async fn load(&self, caches: &CacheStorage, name: &str) -> Option<()> {
        let cache: Cache = JsFuture::from(caches.open(name))
            .await
            .ok()?
            .dyn_into()
            .ok()?;
        // What was saved while the cache was opening.
        for (file, bytes) in self.files.borrow().iter() {
            put(cache.clone(), file, bytes);
        }
        *self.cache.borrow_mut() = Some(cache.clone());
        let keys = JsFuture::from(cache.keys()).await.ok()?;
        for request in Array::from(&keys).iter() {
            let url = request.dyn_into::<Request>().ok()?.url();
            let Some((_, file)) = url.split_once(KEY_PREFIX) else {
                continue;
            };
            if let Some(bytes) = read(&cache, file).await {
                self.files
                    .borrow_mut()
                    .entry(file.to_owned())
                    .or_insert(bytes);
            }
        }
        Some(())
    }
}

async fn read(cache: &Cache, file: &str) -> Option<Vec<u8>> {
    let hit = JsFuture::from(cache.match_with_str(&format!("{KEY_PREFIX}{file}")))
        .await
        .ok()?;
    let response: Response = hit.dyn_into().ok()?;
    let buffer = JsFuture::from(response.array_buffer().ok()?).await.ok()?;
    Some(Uint8Array::new(&buffer).to_vec())
}

/// Stores `bytes` as `file`, when the browser gets to it.
fn put(cache: Cache, file: &str, bytes: &[u8]) {
    let mut body = bytes.to_vec();
    let Ok(response) = Response::new_with_opt_u8_array(Some(&mut body)) else {
        return;
    };
    let stored = cache.put_with_str(&format!("{KEY_PREFIX}{file}"), &response);
    spawn_local(async move {
        if let Err(error) = JsFuture::from(stored).await {
            warn_of(&error);
        }
    });
}

fn warn_of(error: &JsValue) {
    crate::audio::warn(&format!("a moment is not stored: {error:?}"));
}

impl MomentFiles for WebMoments {
    fn names(&self) -> Vec<String> {
        self.files.borrow().keys().cloned().collect()
    }

    fn read(&self, name: &str) -> Option<Vec<u8>> {
        self.files.borrow().get(name).cloned()
    }

    fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        self.files
            .borrow_mut()
            .insert(name.to_owned(), bytes.to_vec());
        if let Some(cache) = self.cache.borrow().clone() {
            put(cache, name, bytes);
        }
        Ok(())
    }

    fn remove(&self, name: &str) -> io::Result<()> {
        self.files.borrow_mut().remove(name);
        if let Some(cache) = self.cache.borrow().clone() {
            let gone = cache.delete_with_str(&format!("{KEY_PREFIX}{name}"));
            spawn_local(async move {
                if let Err(error) = JsFuture::from(gone).await {
                    warn_of(&error);
                }
            });
        }
        Ok(())
    }
}

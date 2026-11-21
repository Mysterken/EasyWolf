//! A container format made up for the tests: `.stub` files holding a few named files, optionally
//! locked with a passphrase. It stands in for "an archive the registry claims by its name, mounts
//! below the loose files (`SE.stub` is `SE/…`, `Data.stub` the `Data` folder itself) and may need
//! the game passphrase for", so the layering, the refusals and the passphrase handling of the
//! front ends are tested without bytes of any real archive format. Behind the `test-support`
//! feature for the front ends' tests.

use std::sync::Arc;

use crate::containers::{
    ContainerError, ContainerProvider, ContainerRegistry, prefix_of_container,
};
use crate::files::{GameFiles, MemoryFiles};
use crate::refusal::Refusal;

/// The extension of the containers: `Sounds.stub`.
pub const EXTENSION: &str = ".stub";

const MAGIC: &[u8; 4] = b"STUB";

/// A `.stub` container holding `files`.
pub fn container(files: &[(&str, &[u8])]) -> Vec<u8> {
    encode(files, None)
}

/// A `.stub` container holding `files` that is read only with `passphrase`.
pub fn locked_container(files: &[(&str, &[u8])], passphrase: &[u8]) -> Vec<u8> {
    encode(files, Some(passphrase))
}

/// The built-in container formats and `.stub`.
pub fn registry() -> ContainerRegistry {
    ContainerRegistry::builtin().with(Box::new(StubProvider))
}

fn encode(files: &[(&str, &[u8])], passphrase: Option<&[u8]>) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    match passphrase {
        Some(passphrase) => {
            out.push(1);
            push_chunk(&mut out, passphrase);
        }
        None => out.push(0),
    }
    for (name, bytes) in files {
        push_chunk(&mut out, name.as_bytes());
        push_chunk(&mut out, bytes);
    }
    out
}

fn push_chunk(out: &mut Vec<u8>, chunk: &[u8]) {
    let len = u32::try_from(chunk.len()).expect("a test chunk fits in 32 bits");
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(chunk);
}

/// The next length-prefixed chunk of `bytes`, which then starts after it.
fn take_chunk<'a>(bytes: &mut &'a [u8]) -> Option<&'a [u8]> {
    let (len, rest) = bytes.split_first_chunk::<4>()?;
    let len = usize::try_from(u32::from_le_bytes(*len)).ok()?;
    let chunk = rest.get(..len)?;
    *bytes = rest.get(len..)?;
    Some(chunk)
}

/// The `.stub` containers, which the default `mount_source` reads whole.
pub struct StubProvider;

impl StubProvider {
    fn unreadable() -> ContainerError {
        ContainerError::Unreadable("not a stub container".to_owned())
    }
}

impl ContainerProvider for StubProvider {
    fn id(&self) -> &'static str {
        "stub"
    }

    fn claims(&self, name: &str, _head: &[u8]) -> bool {
        name.len() > EXTENSION.len()
            && name
                .get(name.len() - EXTENSION.len()..)
                .is_some_and(|tail| tail.eq_ignore_ascii_case(EXTENSION))
    }

    fn mount(&self, name: &str, bytes: Vec<u8>) -> Result<Arc<dyn GameFiles>, ContainerError> {
        self.mount_keyed(name, bytes, None)
    }

    fn mount_keyed(
        &self,
        name: &str,
        bytes: Vec<u8>,
        key: Option<&[u8]>,
    ) -> Result<Arc<dyn GameFiles>, ContainerError> {
        let rest = bytes.strip_prefix(MAGIC).ok_or_else(Self::unreadable)?;
        let (locked, mut rest) = rest.split_first().ok_or_else(Self::unreadable)?;
        if *locked == 1 {
            let passphrase = take_chunk(&mut rest).ok_or_else(Self::unreadable)?;
            match key {
                None => return Err(ContainerError::Refused(Refusal::NeedsKey)),
                Some(given) if given != passphrase => {
                    return Err(ContainerError::Refused(Refusal::WrongKey));
                }
                Some(_) => {}
            }
        }
        let folder = prefix_of_container(name).map_or_else(String::new, |stem| format!("{stem}/"));
        let mut files = MemoryFiles::new();
        while !rest.is_empty() {
            let file = take_chunk(&mut rest).ok_or_else(Self::unreadable)?;
            let file = String::from_utf8_lossy(file).into_owned();
            let content = take_chunk(&mut rest).ok_or_else(Self::unreadable)?;
            files.insert(&format!("{folder}{file}"), content.to_vec());
        }
        Ok(Arc::new(files))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn a_container_round_trips_and_mounts_as_the_folder_of_its_name() {
        let bytes = container(&[("Step.ogg", b"OggS"), ("Sub/Deep.ogg", b"deep")]);
        let registry = registry();
        let data = registry.mount("Data.stub", bytes.clone()).unwrap();
        assert_eq!(data.read("Sub/Deep.ogg"), Some(b"deep".to_vec()));
        let se = registry.mount("SE.STUB", bytes).unwrap();
        assert_eq!(se.read("SE/Step.ogg"), Some(b"OggS".to_vec()));
        assert_eq!(se.read("Step.ogg"), None);
    }

    #[test]
    fn a_locked_container_needs_its_passphrase_and_a_cut_one_is_unreadable() {
        let bytes = locked_container(&[("a", b"a")], b"pass");
        let registry = registry();
        assert_eq!(
            registry.mount("A.stub", bytes.clone()).unwrap_err(),
            ContainerError::Refused(Refusal::NeedsKey)
        );
        registry.set_game_passphrase(Some(b"nope".to_vec()));
        assert_eq!(
            registry.mount("A.stub", bytes.clone()).unwrap_err(),
            ContainerError::Refused(Refusal::WrongKey)
        );
        registry.set_game_passphrase(Some(b"pass".to_vec()));
        assert!(registry.mount("A.stub", bytes.clone()).is_ok());
        let cut = bytes[..bytes.len() - 1].to_vec();
        assert!(matches!(
            registry.mount("A.stub", cut),
            Err(ContainerError::Unreadable(_))
        ));
    }
}

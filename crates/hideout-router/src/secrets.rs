// SPDX-License-Identifier: MIT
//! Module secrets (`[[secrets]]`, §4.7; Foxglove API `secrets.get`/`secrets.set`): kept by the
//! hub in Windows Credential Manager for the current user, one generic credential per module
//! and name. The hub's form only ever writes them and asks whether one is saved; the value
//! goes to its own module only.
//!
//! The names ([`target`]): `<root>/<module>/<name>`, or `<root>/<module>/@<addition>/<name>`
//! for an app whose addition the registry recorded (`hideout_registry::secrets_addition`), so a
//! later add of the same id starts with none. The root ([`root`]) is `Hideout` for the hub on
//! the default folder and `Hideout<folder suffix>` for a hub on any other folder, so two hubs
//! never share a name.
//!
//! Retired names: `<root>-retired/<module>/<16 hex>/<the rest of the name it had>`. When an
//! app is registered that is not the one the list held under its id, what was saved under the
//! id moves there ([`SecretStore::set_aside`]). [`target`] never forms such a name, so no
//! value under one is read or written for an app; removing the app deletes them.

use std::collections::HashMap;

/// At most this many bytes per secret (Foxglove API 1.2).
pub const MAX_SECRET: usize = 2048;

/// Where secrets live. The router holds one: memory ([`MemorySecrets`]) unless the hub gives
/// it [`system_store`] ([`crate::Router::keep_secrets`]).
pub trait SecretStore: Send {
    fn get(&self, target: &str) -> Option<String>;
    /// `None` removes it.
    fn set(&mut self, target: &str, value: Option<&str>) -> Result<(), String>;
    /// Removes every secret saved under `root` for `module`, whatever its name (also names an
    /// older version declared, names of an earlier addition and retired names). Other
    /// modules' and other roots' secrets are never touched.
    fn remove_all(&mut self, root: &str, module: &str) -> Result<(), String>;
    /// Moves every value saved under `root` for `module` to a retired name, except those of
    /// the addition `keep`. Nothing is overwritten, and a value leaves its name only after a
    /// byte-identical copy was read back from the store. `Ok` means none is left under a name
    /// an app of this id can be handed, but for `keep`'s. A store that can't do it answers an
    /// error.
    fn set_aside(&mut self, _root: &str, _module: &str, _keep: &str) -> Result<(), String> {
        Err("this store can't set saved secrets aside".into())
    }
    /// The names saved under `root` for `module`: the same names [`Self::remove_all`] deletes.
    /// Names only: Hideout does not look at any value or keep one. The question is the
    /// returned closure, so a caller runs it without the lock it holds the store under. An
    /// error means unknown, never "none"; a store that can't list answers one.
    fn names(&self, _root: &str, _module: &str) -> Listing {
        unlisted("this store can't list its names")
    }
}

/// A question for one module's saved names ([`SecretStore::names`]).
pub type Listing = Box<dyn FnOnce() -> Result<Vec<String>, String> + Send>;

/// A [`Listing`] that answers "unknown", with why.
pub fn unlisted(why: &str) -> Listing {
    let why = why.to_string();
    Box::new(move || Err(why))
}

/// How the hub's list of apps says which addition of an app it holds now
/// (`hideout_registry::secrets_addition`). An error means no saved secret is that app's.
pub type Additions =
    Box<dyn Fn(&str) -> Result<Option<String>, hideout_registry::NoAddition> + Send>;

/// What every credential name of one hub starts with, before the `/`. `folder_suffix` is the
/// hub's instance suffix: empty for the default folder (the installed hub's names), else
/// [`crate::server::folder_suffix`] of its folder.
pub fn root(folder_suffix: &str) -> String {
    format!("Hideout{folder_suffix}")
}

/// The credential name for a module's secret under one hub's `root`.
pub fn target(root: &str, module: &str, addition: Option<&str>, name: &str) -> String {
    let p = prefix(root, module);
    match addition {
        Some(a) => format!("{p}@{a}/{name}"),
        None => format!("{p}{name}"),
    }
}

/// Whether `listed` holds a value saved under `name` for this app that the addition `current`
/// does not use: one saved for another addition, before additions were recorded, or retired.
pub fn saved_earlier(
    listed: &[String],
    root: &str,
    module: &str,
    current: Option<&str>,
    name: &str,
) -> bool {
    let live = prefix(root, module);
    let retired = prefix(&retired_root(root), module);
    let now = target(root, module, current, name);
    // What follows the module's prefix (and, in a retired name, its own part).
    let is_it = |rest: &str| {
        rest == name
            || rest
                .strip_prefix('@')
                .and_then(|r| r.split_once('/'))
                .is_some_and(|(_, saved)| saved == name)
    };
    listed.iter().any(|t| {
        (*t != now && t.strip_prefix(&live).is_some_and(is_it))
            || t.strip_prefix(&retired)
                .and_then(|r| r.split_once('/'))
                .is_some_and(|(_, rest)| is_it(rest))
    })
}

/// What every credential name of `module` under `root` starts with, and no other module's or
/// root's does (neither holds a `/`).
fn prefix(root: &str, module: &str) -> String {
    format!("{root}/{module}/")
}

/// The root of one hub's retired names. Every name [`target`] forms has a `/` right after its
/// root, and this has a `-` there, so no module id or secret name leads from one to the other.
fn retired_root(root: &str) -> String {
    format!("{root}-retired")
}

/// What follows `prefix` in `name`, when `name` starts with it. ASCII case is ignored, as the
/// store ignores it in a name.
fn under<'a>(name: &'a str, prefix: &str) -> Option<&'a str> {
    let start = name.get(..prefix.len())?;
    start
        .eq_ignore_ascii_case(prefix)
        .then(|| &name[prefix.len()..])
}

/// Whether `part` (a root or a module id) can be asked for as a whole: non-empty, with none of
/// the characters that would widen the match (`*`) or reach another's names (`/`, `\`).
fn whole(part: &str) -> bool {
    !part.is_empty() && !part.contains(['*', '/', '\\', '\0'])
}

/// Calls `each` with the two prefixes one module's values can be under, the retired one also
/// when the first call fails. An error if either call failed.
fn both_prefixes(
    root: &str,
    module: &str,
    mut each: impl FnMut(&str) -> Result<(), String>,
) -> Result<(), String> {
    let live = each(&prefix(root, module));
    let retired = each(&prefix(&retired_root(root), module));
    live.and(retired)
}

/// The raw operations [`move_aside`] is written over, so a test can fail any one of them.
trait Raw {
    /// One stored value with everything the store keeps beside it.
    type Entry;
    /// The names that start with `prefix` ([`under`]). Nothing there is `Ok`.
    fn list(&self, prefix: &str) -> Result<Vec<String>, String>;
    /// `Ok(None)` when there is no such name.
    fn read(&self, target: &str) -> Result<Option<Self::Entry>, String>;
    fn value(entry: &Self::Entry) -> &[u8];
    /// Saves `entry` under `target`, all but the name as it was. It replaces what is there.
    fn write(&mut self, target: &str, entry: &Self::Entry) -> Result<(), String>;
    /// A missing name is `Ok`.
    fn delete(&mut self, target: &str) -> Result<(), String>;
}

/// How many retired names are asked for before one copy is given up.
const TAG_TRIES: usize = 8;

/// A retired name's own part: 16 hex digits a later move is unlikely to pick again. A name
/// that is taken is never written ([`move_aside`] asks first).
fn new_tag() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::BuildHasher;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let n = RandomState::new().hash_one((now, std::process::id()));
    format!("{n:016x}")
}

/// [`SecretStore::set_aside`] over a store's raw operations.
fn set_aside_in<R: Raw>(store: &mut R, root: &str, module: &str, keep: &str) -> Result<(), String> {
    let moved = move_aside(store, root, module, keep, new_tag)?;
    if moved > 0 {
        log::info!("secrets: {module}: {moved} saved earlier set aside");
    }
    Ok(())
}

/// Copies every value of `module` under `root` (all but the addition `keep`'s) to a retired
/// name and reads each copy back; only then are the originals removed. The first failure ends
/// it, and each value is then under its own name, a retired one, or both. Answers how many
/// were moved. No error text holds a name or a value.
fn move_aside<R: Raw>(
    store: &mut R,
    root: &str,
    module: &str,
    keep: &str,
    mut tag: impl FnMut() -> String,
) -> Result<usize, String> {
    if !whole(root) || !whole(module) || !whole(keep) {
        return Err("not a module id".into());
    }
    let live = prefix(root, module);
    let retired = prefix(&retired_root(root), module);
    let kept = format!("@{keep}/");
    // Each name to move, with what follows the module's prefix.
    let in_scope = |store: &R| -> Result<Vec<(String, String)>, String> {
        let names = store
            .list(&live)
            .map_err(|e| format!("listing the saved secrets: {e}"))?;
        Ok(names
            .into_iter()
            .filter_map(|n| {
                let rest = under(&n, &live)?.to_string();
                (!rest.starts_with(&kept)).then_some((n, rest))
            })
            .collect())
    };
    let read = |store: &R, target: &str| {
        store
            .read(target)
            .map_err(|e| format!("reading a saved secret: {e}"))
    };
    // Whether `target` holds exactly the bytes of `entry`.
    let holds = |store: &R, target: &str, entry: &R::Entry| -> Result<bool, String> {
        Ok(read(store, target)?.is_some_and(|c| R::value(&c) == R::value(entry)))
    };
    let found = in_scope(store)?;
    if found.is_empty() {
        return Ok(0);
    }
    let mut aside = store
        .list(&retired)
        .map_err(|e| format!("listing the retired secrets: {e}"))?;
    let mut now = tag();
    // Each original with the retired name that holds its copy.
    let mut copied = Vec::new();
    for (original, rest) in found {
        let Some(entry) = read(store, &original)? else {
            continue;
        };
        // A copy an earlier try made is used again, so tries don't pile up.
        let mut copy = None;
        for name in &aside {
            let same_rest = under(name, &retired)
                .and_then(|r| r.split_once('/'))
                .is_some_and(|(_, r)| r == rest);
            if same_rest && holds(store, name, &entry)? {
                copy = Some(name.clone());
                break;
            }
        }
        let copy = match copy {
            Some(name) => name,
            None => {
                let mut tries = 1;
                let free = loop {
                    let name = format!("{retired}{now}/{rest}");
                    // The store replaces on write, so the name is asked for first.
                    if read(store, &name)?.is_none() {
                        break name;
                    }
                    if tries == TAG_TRIES {
                        return Err("no unused retired name was found".into());
                    }
                    tries += 1;
                    now = tag();
                };
                store
                    .write(&free, &entry)
                    .map_err(|e| format!("saving a retired copy: {e}"))?;
                if !holds(store, &free, &entry)? {
                    return Err("a retired copy did not read back the same".into());
                }
                aside.push(free.clone());
                free
            }
        };
        copied.push((original, copy));
    }
    for (original, copy) in &copied {
        let Some(entry) = read(store, original)? else {
            continue;
        };
        // Both are read again: an original goes only while its copy is there and the same.
        if !holds(store, copy, &entry)? {
            return Err("a saved secret changed while it was set aside".into());
        }
        store
            .delete(original)
            .map_err(|e| format!("removing an earlier name: {e}"))?;
    }
    let left = in_scope(store)?.len();
    if left > 0 {
        return Err(format!(
            "{left} saved secrets are still under earlier names"
        ));
    }
    Ok(copied.len())
}

/// In memory, for tests and non-Windows builds.
#[derive(Default)]
pub struct MemorySecrets(pub HashMap<String, String>);

impl SecretStore for MemorySecrets {
    fn get(&self, target: &str) -> Option<String> {
        self.0.get(target).cloned()
    }

    fn set(&mut self, target: &str, value: Option<&str>) -> Result<(), String> {
        match value {
            Some(v) => self.0.insert(target.into(), v.into()),
            None => self.0.remove(target),
        };
        Ok(())
    }

    fn remove_all(&mut self, root: &str, module: &str) -> Result<(), String> {
        if !whole(root) || !whole(module) {
            return Err("not a module id".into());
        }
        both_prefixes(root, module, |p| {
            self.0.retain(|k, _| under(k, p).is_none());
            Ok(())
        })
    }

    fn set_aside(&mut self, root: &str, module: &str, keep: &str) -> Result<(), String> {
        set_aside_in(self, root, module, keep)
    }

    fn names(&self, root: &str, module: &str) -> Listing {
        if !whole(root) || !whole(module) {
            return unlisted("not a module id");
        }
        let mut found = Vec::new();
        let listed = both_prefixes(root, module, |p| {
            found.extend(self.list(p)?);
            Ok(())
        });
        Box::new(move || listed.map(|()| found))
    }
}

impl Raw for MemorySecrets {
    type Entry = String;

    fn list(&self, prefix: &str) -> Result<Vec<String>, String> {
        Ok(self
            .0
            .keys()
            .filter(|k| under(k, prefix).is_some())
            .cloned()
            .collect())
    }

    fn read(&self, target: &str) -> Result<Option<String>, String> {
        Ok(self.0.get(target).cloned())
    }

    fn value(entry: &String) -> &[u8] {
        entry.as_bytes()
    }

    fn write(&mut self, target: &str, entry: &String) -> Result<(), String> {
        self.0.insert(target.into(), entry.clone());
        Ok(())
    }

    fn delete(&mut self, target: &str) -> Result<(), String> {
        self.0.remove(target);
        Ok(())
    }
}

/// Windows Credential Manager, current user (generic credentials, persisted per user).
#[cfg(windows)]
pub struct CredentialSecrets;

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A copy of a value's bytes in a buffer of exactly that size, zeroed when dropped. No
/// `Debug`, and never turned into text.
#[cfg(windows)]
struct Blob(Box<[u8]>);

#[cfg(windows)]
impl Drop for Blob {
    fn drop(&mut self) {
        // SAFETY: the pointer and length of the buffer this value owns.
        unsafe { wipe(self.0.as_mut_ptr(), self.0.len()) };
    }
}

/// One credential as `CredReadW` handed it out. Its value is zeroed before it is freed.
#[cfg(windows)]
struct Credential(std::ptr::NonNull<windows_sys::Win32::Security::Credentials::CREDENTIALW>);

#[cfg(windows)]
impl Credential {
    /// The generic credential named `target`; `Ok(None)` when there is none.
    fn read(target: &str) -> Result<Option<Self>, String> {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_NOT_FOUND};
        use windows_sys::Win32::Security::Credentials::{CredReadW, CRED_TYPE_GENERIC};
        let name = wide(target);
        let mut cred = std::ptr::null_mut();
        // SAFETY: `name` is NUL-terminated and outlives the call; the guard frees `cred`.
        if unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred) } == 0 {
            // SAFETY: read right after the failed call on this thread.
            return if unsafe { GetLastError() } == ERROR_NOT_FOUND {
                Ok(None)
            } else {
                Err(std::io::Error::last_os_error().to_string())
            };
        }
        std::ptr::NonNull::new(cred)
            .map(|c| Some(Self(c)))
            .ok_or_else(|| "the store answered with no credential".into())
    }

    fn value(&self) -> &[u8] {
        // SAFETY: CredReadW succeeded, so the pointer is a credential with a blob of
        // `CredentialBlobSize` bytes until the CredFree in `drop`.
        unsafe {
            let c = self.0.as_ref();
            if c.CredentialBlob.is_null() {
                &[]
            } else {
                std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize)
            }
        }
    }
}

#[cfg(windows)]
impl Drop for Credential {
    fn drop(&mut self) {
        use windows_sys::Win32::Security::Credentials::CredFree;
        // SAFETY: the pointer CredReadW handed out, freed here only; its blob is
        // `CredentialBlobSize` writable bytes of that allocation.
        unsafe {
            let c = self.0.as_ref();
            wipe(c.CredentialBlob, c.CredentialBlobSize as usize);
            CredFree(self.0.as_ptr() as *const _);
        }
    }
}

#[cfg(windows)]
impl SecretStore for CredentialSecrets {
    fn get(&self, target: &str) -> Option<String> {
        let cred = Credential::read(target).ok().flatten()?;
        std::str::from_utf8(cred.value()).ok().map(str::to_string)
    }

    fn set(&mut self, target: &str, value: Option<&str>) -> Result<(), String> {
        use windows_sys::Win32::Security::Credentials::{
            CredDeleteW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
        };
        let mut name = wide(target);
        let Some(v) = value else {
            // SAFETY: `name` is NUL-terminated and outlives the call. A missing one is fine.
            unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) };
            return Ok(());
        };
        let mut blob = Blob(v.as_bytes().into());
        let mut user = wide("Hideout");
        // SAFETY: all-zero is a valid CREDENTIALW (null pointers, zero sizes).
        let mut cred: CREDENTIALW = unsafe { std::mem::zeroed() };
        cred.Type = CRED_TYPE_GENERIC;
        cred.TargetName = name.as_mut_ptr();
        cred.CredentialBlobSize = blob.0.len() as u32;
        cred.CredentialBlob = blob.0.as_mut_ptr();
        // Per user, on this PC only (not roamed).
        cred.Persist = CRED_PERSIST_LOCAL_MACHINE;
        cred.UserName = user.as_mut_ptr();
        // SAFETY: every pointer in `cred` points into a buffer alive for the call.
        let ok = unsafe { CredWriteW(&cred, 0) };
        if ok == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(())
    }

    fn remove_all(&mut self, root: &str, module: &str) -> Result<(), String> {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_NOT_FOUND};
        use windows_sys::Win32::Security::Credentials::{CredDeleteW, CRED_TYPE_GENERIC};
        if !whole(root) || !whole(module) {
            return Err("not a module id".into());
        }
        let mut failed = None;
        both_prefixes(root, module, |p| {
            each_name(p, |name, _| {
                // SAFETY: `name` is the NUL-terminated name `each_name` holds for this
                // call; the error is read right after the failed call on this thread.
                unsafe {
                    if CredDeleteW(name, CRED_TYPE_GENERIC, 0) == 0
                        && GetLastError() != ERROR_NOT_FOUND
                    {
                        failed = Some(std::io::Error::last_os_error().to_string());
                    }
                }
            })
        })?;
        failed.map_or(Ok(()), Err)
    }

    fn set_aside(&mut self, root: &str, module: &str, keep: &str) -> Result<(), String> {
        set_aside_in(self, root, module, keep)
    }

    fn names(&self, root: &str, module: &str) -> Listing {
        if !whole(root) || !whole(module) {
            return unlisted("not a module id");
        }
        let (root, module) = (root.to_string(), module.to_string());
        Box::new(move || {
            let mut found = Vec::new();
            both_prefixes(&root, &module, |p| {
                found.extend(CredentialSecrets.list(p)?);
                Ok(())
            })?;
            Ok(found)
        })
    }
}

#[cfg(windows)]
impl Raw for CredentialSecrets {
    type Entry = Credential;

    fn list(&self, prefix: &str) -> Result<Vec<String>, String> {
        let mut found = Vec::new();
        each_name(prefix, |_, name| found.push(name.to_string()))?;
        Ok(found)
    }

    fn read(&self, target: &str) -> Result<Option<Credential>, String> {
        Credential::read(target)
    }

    fn value(entry: &Credential) -> &[u8] {
        entry.value()
    }

    fn write(&mut self, target: &str, entry: &Credential) -> Result<(), String> {
        use windows_sys::Win32::Security::Credentials::CredWriteW;
        let mut name = wide(target);
        // SAFETY: a copy of the struct `entry` owns; its pointers stay valid while `entry`
        // lives. Only the name is changed.
        let mut copy = unsafe { *entry.0.as_ptr() };
        copy.TargetName = name.as_mut_ptr();
        // SAFETY: every pointer in `copy` points into `name` or `entry`, alive for the call.
        if unsafe { CredWriteW(&copy, 0) } == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(())
    }

    fn delete(&mut self, target: &str) -> Result<(), String> {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_NOT_FOUND};
        use windows_sys::Win32::Security::Credentials::{CredDeleteW, CRED_TYPE_GENERIC};
        let name = wide(target);
        // SAFETY: `name` is NUL-terminated and outlives the call.
        if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } != 0 {
            return Ok(());
        }
        // SAFETY: read right after the failed call on this thread.
        if unsafe { GetLastError() } == ERROR_NOT_FOUND {
            return Ok(());
        }
        Err(std::io::Error::last_os_error().to_string())
    }
}

/// Calls `each` for every generic credential of the current user whose name starts with `p`,
/// with the name as the store holds it (NUL-terminated, valid during the call) and as text.
/// The store hands every value back with its name; Hideout does not look at them, and wipes
/// them before the list is freed. Nothing found is `Ok`.
#[cfg(windows)]
fn each_name(p: &str, mut each: impl FnMut(*const u16, &str)) -> Result<(), String> {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_NOT_FOUND};
    use windows_sys::Win32::Security::Credentials::{
        CredEnumerateW, CredFree, CREDENTIALW, CRED_TYPE_GENERIC,
    };
    let filter = wide(&format!("{p}*"));
    let mut count = 0u32;
    let mut list: *mut *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: `filter` is NUL-terminated and outlives the call; `list` is freed below.
    if unsafe { CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut list) } == 0 {
        // SAFETY: read right after the failed call on this thread.
        return if unsafe { GetLastError() } == ERROR_NOT_FOUND {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error().to_string())
        };
    }
    // SAFETY: CredEnumerateW succeeded, so `list` holds `count` valid credential pointers
    // until CredFree; each TargetName is a NUL-terminated string inside that block, and each
    // blob is `CredentialBlobSize` writable bytes of it.
    unsafe {
        for c in std::slice::from_raw_parts(list, count as usize) {
            let c = &**c;
            if c.Type == CRED_TYPE_GENERIC && !c.TargetName.is_null() {
                let len = (0..).take_while(|&i| *c.TargetName.add(i) != 0).count();
                let name = String::from_utf16_lossy(std::slice::from_raw_parts(c.TargetName, len));
                // Only names under this prefix, checked again here rather than trusting the
                // filter alone.
                if under(&name, p).is_some() {
                    each(c.TargetName, &name);
                }
            }
            wipe(c.CredentialBlob, c.CredentialBlobSize as usize);
        }
        CredFree(list as *const _);
    }
    Ok(())
}

/// Overwrites `len` bytes at `blob` with zeros, in writes the compiler may not drop. A null
/// `blob` is left alone.
///
/// # Safety
/// `blob` is null or valid for writes of `len` bytes.
#[cfg(windows)]
unsafe fn wipe(blob: *mut u8, len: usize) {
    if blob.is_null() {
        return;
    }
    for i in 0..len {
        // SAFETY: `i` is below `len`, so inside what the caller vouched for.
        unsafe { std::ptr::write_volatile(blob.add(i), 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

/// The user's own store, which the running hub gives its router: Credential Manager on
/// Windows. No test may use it.
pub fn system_store() -> Box<dyn SecretStore> {
    #[cfg(windows)]
    {
        Box::new(CredentialSecrets)
    }
    #[cfg(not(windows))]
    {
        Box::new(MemorySecrets::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(names: &[&str]) -> MemorySecrets {
        MemorySecrets(
            names
                .iter()
                .map(|n| (n.to_string(), "v".to_string()))
                .collect(),
        )
    }

    fn left(s: &MemorySecrets) -> Vec<String> {
        let mut v: Vec<String> = s.0.keys().cloned().collect();
        v.sort();
        v
    }

    /// What must hold: the installed hub's names are the ones its users' secrets are saved
    /// under, and a hub on another folder shares none with it or with a third folder's hub.
    #[test]
    fn each_hub_folder_has_its_own_names_and_the_default_folder_keeps_the_old_ones() {
        let installed = root("");
        assert_eq!(
            target(&installed, "a.b", None, "token"),
            "Hideout/a.b/token"
        );
        let of = |folder: &str| root(&crate::server::folder_suffix(std::path::Path::new(folder)));
        let (one, two) = (of(r"C:\lab\one"), of(r"C:\lab\two"));
        assert_ne!(one, two);
        for lab in [&one, &two] {
            assert!(lab.starts_with("Hideout."), "{lab}");
            assert!(!target(lab, "a.b", None, "token").starts_with("Hideout/"));
        }
        assert_eq!(
            target(&installed, "a.b", Some("0f"), "token"),
            "Hideout/a.b/@0f/token"
        );
    }

    #[test]
    fn remove_all_takes_every_name_of_one_module_and_no_other() {
        let mut s = store(&[
            "Hideout/a.b/token",
            "Hideout/a.b/old name",
            "Hideout/a.b/@0f/token",
            "Hideout/a.bc/token",
            "Hideout/a/token",
            "Hideout.00/a.b/token",
            "Other/a.b/token",
        ]);
        s.remove_all("Hideout", "a.b").unwrap();
        assert_eq!(
            left(&s),
            [
                "Hideout.00/a.b/token",
                "Hideout/a.bc/token",
                "Hideout/a/token",
                "Other/a.b/token"
            ]
        );
    }

    /// What must hold: a hub on its own folder deletes only its own names.
    #[test]
    fn remove_all_under_another_root_leaves_the_installed_hubs_names() {
        let mut s = store(&["Hideout/a.b/token", "Hideout.00/a.b/token"]);
        s.remove_all("Hideout.00", "a.b").unwrap();
        assert_eq!(left(&s), ["Hideout/a.b/token"]);
    }

    /// What must hold: a listing names exactly one app's own prefix under one root, and a
    /// store that can't answer says so rather than "none".
    #[test]
    fn a_listing_stays_inside_one_modules_prefix_and_an_error_is_unknown() {
        let s = store(&[
            "Hideout/a.b/token",
            "Hideout/a.b/@0f/token",
            "Hideout/a.bc/token",
            "Hideout/a/token",
            "Hideout.00/a.b/token",
            "Other/a.b/token",
        ]);
        let mut found = s.names("Hideout", "a.b")().unwrap();
        found.sort();
        assert_eq!(found, ["Hideout/a.b/@0f/token", "Hideout/a.b/token"]);
        assert_eq!(s.names("Hideout", "a.none")(), Ok(Vec::new()));
        for bad in ["", "*", "a*", "a/b", "a\\b", "a\0"] {
            assert!(s.names("Hideout", bad)().is_err(), "{bad:?}");
            assert!(s.names(bad, "a.b")().is_err(), "{bad:?}");
        }
        struct Blind;
        impl SecretStore for Blind {
            fn get(&self, _: &str) -> Option<String> {
                None
            }
            fn set(&mut self, _: &str, _: Option<&str>) -> Result<(), String> {
                Ok(())
            }
            fn remove_all(&mut self, _: &str, _: &str) -> Result<(), String> {
                Ok(())
            }
        }
        assert!(Blind.names("Hideout", "a.b")().is_err());
        // Nor does a store that can't set names aside say it did.
        assert!(Blind.set_aside("Hideout", "a.b", "0f").is_err());
    }

    #[test]
    fn an_earlier_value_is_the_same_name_under_another_or_no_addition() {
        let has = |names: &[&str], current: Option<&str>| {
            let listed: Vec<String> = names.iter().map(|n| n.to_string()).collect();
            saved_earlier(&listed, "Hideout", "a.b", current, "token")
        };
        // Another addition, and no addition.
        assert!(has(&["Hideout/a.b/@0f/token"], Some("1e")));
        assert!(has(&["Hideout/a.b/@0f/token"], None));
        assert!(has(&["Hideout/a.b/token"], Some("1e")));
        // The current one only is not an earlier one.
        assert!(!has(&["Hideout/a.b/@1e/token"], Some("1e")));
        assert!(!has(&["Hideout/a.b/token"], None));
        // Other names, other apps, other roots.
        assert!(!has(
            &[
                "Hideout/a.b/other",
                "Hideout/a.b/@0f/token2",
                "Hideout/a.b/@0f/x/token",
                "Hideout/a.bc/token",
                "Hideout.00/a.b/token",
            ],
            Some("1e")
        ));
        assert!(!has(&[], Some("1e")));
    }

    const RETIRED: &str = "Hideout-retired/a.b/";

    /// A store of names that each hold their own value, so a test can follow every value.
    fn distinct(names: &[&str]) -> MemorySecrets {
        MemorySecrets(
            names
                .iter()
                .map(|n| (n.to_string(), format!("value of {n}")))
                .collect(),
        )
    }

    /// What was set aside, as (rest after the retired name's own part, value), sorted.
    fn retired(s: &MemorySecrets) -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> =
            s.0.iter()
                .filter_map(|(k, v)| {
                    let (tag, rest) = k.strip_prefix(RETIRED)?.split_once('/')?;
                    assert_eq!(tag.len(), 16, "{k}");
                    assert!(tag.bytes().all(|b| b.is_ascii_hexdigit()), "{k}");
                    Some((rest.to_string(), v.clone()))
                })
                .collect();
        v.sort();
        v
    }

    const OLDER: [&str; 5] = [
        "Hideout/a.b/token",
        "Hideout/a.b/an older name/with a part",
        "Hideout/a.b/@0f0f/token",
        "hideout/A.B/other case",
        "Hideout/a.b/@keptx/token",
    ];
    const NOT_THIS_APPS: [&str; 6] = [
        "Hideout/a.bc/token",
        "Hideout/a/token",
        "Hideout.00/a.b/token",
        "Hideout.00-retired/a.b/0000000000000000/token",
        "Hideout-retired/a.bc/0000000000000000/token",
        "Other/a.b/token",
    ];
    const KEPT: &str = "Hideout/a.b/@kept/token";

    fn full() -> MemorySecrets {
        let all: Vec<&str> = OLDER
            .iter()
            .chain(&NOT_THIS_APPS)
            .chain([&KEPT])
            .copied()
            .collect();
        distinct(&all)
    }

    /// Every value that was there is under its own name or a retired one of this app, and
    /// what is not this app's to move is as it was.
    fn nothing_lost(s: &MemorySecrets, before: &MemorySecrets, at: &str) {
        for (name, value) in &before.0 {
            let own = s.0.get(name) == Some(value);
            let aside =
                s.0.iter()
                    .any(|(k, v)| k.starts_with(RETIRED) && v == value);
            assert!(own || aside, "{at}: lost {name}");
            if !OLDER.contains(&name.as_str()) {
                assert!(own, "{at}: touched {name}");
            }
        }
    }

    /// What a finished move leaves, however many tries it took.
    fn all_set_aside(s: &MemorySecrets, at: &str) {
        let mut left: Vec<&str> = NOT_THIS_APPS.iter().chain([&KEPT]).copied().collect();
        left.sort();
        let mut found: Vec<&str> =
            s.0.keys()
                .map(String::as_str)
                .filter(|k| !k.starts_with(RETIRED))
                .collect();
        found.sort();
        assert_eq!(found, left, "{at}");
        let mut moved: Vec<(String, String)> = OLDER
            .iter()
            .map(|n| {
                (
                    n["Hideout/a.b/".len()..].to_string(),
                    format!("value of {n}"),
                )
            })
            .collect();
        moved.sort();
        assert_eq!(retired(s), moved, "{at}: one copy of each, none piled up");
    }

    /// What must hold: every name of the app leaves for a retired one but the kept
    /// addition's, with its value; other apps' and other hubs' names are as they were.
    #[test]
    fn setting_aside_moves_every_name_but_the_kept_additions() {
        let mut s = full();
        s.set_aside("Hideout", "a.b", "kept").unwrap();
        nothing_lost(&s, &full(), "once");
        all_set_aside(&s, "once");
        // Again with nothing to move: no change.
        let after = left(&s);
        s.set_aside("Hideout", "a.b", "kept").unwrap();
        assert_eq!(left(&s), after);
        // Nothing saved at all is fine too.
        let mut empty = MemorySecrets::default();
        empty.set_aside("Hideout", "a.b", "kept").unwrap();
        assert!(empty.0.is_empty());
    }

    /// What must hold: a hub on its own folder moves only its own names: neither the default
    /// folder's nor a third folder's.
    #[test]
    fn setting_aside_under_one_root_touches_no_other_roots_names() {
        let names = [
            "Hideout/a.b/token",
            "Hideout.0000000000000000/a.b/token",
            "Hideout.0123456789abcdef/a.b/token",
            "Hideout-retired/a.b/0000000000000000/token",
        ];
        let mut s = distinct(&names);
        let lab = "Hideout.0123456789abcdef";
        s.set_aside(lab, "a.b", "kept").unwrap();
        let after = left(&s);
        for kept in [names[0], names[1], names[3]] {
            assert!(after.contains(&kept.to_string()), "{kept}");
        }
        assert_eq!(after.len(), 4, "{after:?}");
        assert!(after
            .iter()
            .any(|n| n.starts_with(&format!("{lab}-retired/a.b/")) && n.ends_with("/token")));
        // Removing the app in that hub deletes its own names and no other's.
        s.remove_all(lab, "a.b").unwrap();
        assert_eq!(left(&s), {
            let mut v = vec![names[0], names[1], names[3]];
            v.sort();
            v
        });
    }

    /// What must hold: no name a hub forms for an app, whatever its secret is called, is a
    /// retired name.
    #[test]
    fn no_target_is_a_retired_name() {
        let names = [
            "token",
            "a/b",
            "@x",
            "@x/token",
            "-retired",
            "-retired/a.b/0000000000000000/token",
            "..",
            "../../Hideout-retired/a.b/x",
            "..\\x",
            "TOKEN",
        ];
        let modules = ["a.b", "A.B", "a.b-retired", "-retired", ".."];
        for hub in ["Hideout", "Hideout.0123456789abcdef"] {
            let aside: Vec<String> = ["Hideout", "Hideout.0123456789abcdef"]
                .iter()
                .map(|r| format!("{}/", retired_root(r)))
                .collect();
            for module in modules {
                for name in names {
                    for addition in [None, Some("0f"), Some("-retired")] {
                        let t = target(hub, module, addition, name);
                        for a in &aside {
                            assert_eq!(under(&t, a), None, "{t}");
                        }
                    }
                }
            }
        }
    }

    /// What must hold: a retired name that is taken is left as it is and another is picked; a
    /// copy with the same bytes is used again; with no free name nothing is removed.
    #[test]
    fn a_taken_retired_name_is_never_written() {
        let taken = format!("{RETIRED}1111111111111111/token");
        let mut s = distinct(&["Hideout/a.b/token", &taken]);
        let mut tags = ["1111111111111111", "2222222222222222"].into_iter();
        move_aside(&mut s, "Hideout", "a.b", "kept", || {
            tags.next().unwrap().to_string()
        })
        .unwrap();
        assert_eq!(s.0[&taken], format!("value of {taken}"));
        assert_eq!(
            s.0[&format!("{RETIRED}2222222222222222/token")],
            "value of Hideout/a.b/token"
        );
        assert_eq!(s.0.len(), 2);

        // The same bytes are already there: no second copy.
        s.0.insert(
            "Hideout/a.b/token".into(),
            "value of Hideout/a.b/token".into(),
        );
        s.set_aside("Hideout", "a.b", "kept").unwrap();
        assert_eq!(s.0.len(), 2);
        assert!(!s.0.contains_key("Hideout/a.b/token"));

        // Every tag taken.
        let mut s = distinct(&["Hideout/a.b/token", &taken]);
        let before = s.0.clone();
        let mut asked = 0;
        assert!(move_aside(&mut s, "Hideout", "a.b", "kept", || {
            asked += 1;
            "1111111111111111".to_string()
        })
        .is_err());
        assert_eq!(asked, TAG_TRIES);
        assert_eq!(s.0, before);
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Fault {
        /// The operation does nothing and says it failed.
        Refused,
        /// The operation is done and then says it failed: a stop right after it.
        DoneThenFailed,
        /// A write that saves other bytes and says it worked.
        WrongBytes,
    }

    /// The memory store with one raw operation (counted from 0) going wrong.
    struct Faulty {
        inner: MemorySecrets,
        at: usize,
        fault: Fault,
        done: std::cell::RefCell<Vec<&'static str>>,
    }

    impl Faulty {
        fn new(inner: MemorySecrets, at: usize, fault: Fault) -> Self {
            Self {
                inner,
                at,
                fault,
                done: Default::default(),
            }
        }
        /// Whether this operation is the one that goes wrong.
        fn hit(&self, what: &'static str) -> bool {
            self.done.borrow_mut().push(what);
            // `at` may be `usize::MAX`, for no operation going wrong.
            self.done.borrow().len() - 1 == self.at
        }
    }

    impl Raw for Faulty {
        type Entry = String;
        fn list(&self, prefix: &str) -> Result<Vec<String>, String> {
            if self.hit("list") {
                return Err("list failed".into());
            }
            self.inner.list(prefix)
        }
        fn read(&self, target: &str) -> Result<Option<String>, String> {
            if self.hit("read") {
                return Err("read failed".into());
            }
            self.inner.read(target)
        }
        fn value(entry: &String) -> &[u8] {
            entry.as_bytes()
        }
        fn write(&mut self, target: &str, entry: &String) -> Result<(), String> {
            let hit = self.hit("write");
            match self.fault {
                Fault::Refused if hit => Err("write failed".into()),
                Fault::DoneThenFailed if hit => {
                    self.inner.write(target, entry)?;
                    Err("write failed".into())
                }
                Fault::WrongBytes if hit => self.inner.write(target, &"cut".to_string()),
                _ => self.inner.write(target, entry),
            }
        }
        fn delete(&mut self, target: &str) -> Result<(), String> {
            let hit = self.hit("delete");
            match self.fault {
                Fault::Refused if hit => Err("delete failed".into()),
                Fault::DoneThenFailed if hit => {
                    self.inner.delete(target)?;
                    Err("delete failed".into())
                }
                _ => self.inner.delete(target),
            }
        }
    }

    /// What must hold: whichever single operation of a move fails, the move says so, every
    /// value is still under its own name or a retired one, no original is removed before every
    /// copy was read back, and the next try finishes.
    #[test]
    fn a_stop_at_every_step_loses_nothing_and_the_next_try_finishes() {
        let mut tags = 0;
        let mut tag = move || {
            tags += 1;
            format!("{tags:016x}")
        };
        let mut clean = Faulty::new(full(), usize::MAX, Fault::Refused);
        move_aside(&mut clean, "Hideout", "a.b", "kept", &mut tag).unwrap();
        let steps = clean.done.into_inner();
        for kind in ["list", "read", "write", "delete"] {
            assert!(steps.contains(&kind), "{kind}");
        }
        for (at, step) in steps.iter().enumerate() {
            for fault in [Fault::Refused, Fault::DoneThenFailed, Fault::WrongBytes] {
                let applies = match fault {
                    Fault::Refused => true,
                    Fault::DoneThenFailed => matches!(*step, "write" | "delete"),
                    Fault::WrongBytes => *step == "write",
                };
                if !applies {
                    continue;
                }
                let at_step = format!("{fault:?} at {at} ({step})");
                let mut s = Faulty::new(full(), at, fault);
                let result = move_aside(&mut s, "Hideout", "a.b", "kept", &mut tag);
                assert!(result.is_err(), "{at_step}");
                nothing_lost(&s.inner, &full(), &at_step);
                let done = s.done.into_inner();
                // Up to the first delete, no original has gone.
                if !done[..at].contains(&"delete") && *step != "delete" {
                    for name in OLDER {
                        assert!(s.inner.0.contains_key(name), "{at_step}: {name}");
                    }
                }
                // A value that was saved wrong stays where it is and is not used.
                if fault == Fault::WrongBytes {
                    s.inner.0.retain(|_, v| v != "cut");
                }
                s.inner.set_aside("Hideout", "a.b", "kept").unwrap();
                nothing_lost(&s.inner, &full(), &at_step);
                all_set_aside(&s.inner, &at_step);
            }
        }
    }

    /// A store where something else happens to one original between its copy and its removal,
    /// or a removal leaves the name in place.
    struct Meddled {
        inner: MemorySecrets,
        /// Runs right after the first write.
        after_write: Option<fn(&mut MemorySecrets)>,
        delete_does_nothing: bool,
    }

    impl Raw for Meddled {
        type Entry = String;
        fn list(&self, prefix: &str) -> Result<Vec<String>, String> {
            self.inner.list(prefix)
        }
        fn read(&self, target: &str) -> Result<Option<String>, String> {
            self.inner.read(target)
        }
        fn value(entry: &String) -> &[u8] {
            entry.as_bytes()
        }
        fn write(&mut self, target: &str, entry: &String) -> Result<(), String> {
            self.inner.write(target, entry)?;
            if let Some(then) = self.after_write.take() {
                then(&mut self.inner);
            }
            Ok(())
        }
        fn delete(&mut self, target: &str) -> Result<(), String> {
            if self.delete_does_nothing {
                return Ok(());
            }
            self.inner.delete(target)
        }
    }

    #[test]
    fn a_changed_original_or_a_name_left_behind_is_an_error() {
        // Saved again after its copy was made: the new value stays where it is.
        let mut s = Meddled {
            inner: distinct(&["Hideout/a.b/token"]),
            after_write: Some(|s| {
                s.0.insert("Hideout/a.b/token".into(), "newer".into());
            }),
            delete_does_nothing: false,
        };
        assert!(move_aside(&mut s, "Hideout", "a.b", "kept", new_tag).is_err());
        assert_eq!(s.inner.0["Hideout/a.b/token"], "newer");
        assert_eq!(s.inner.0.len(), 2);
        // The next try sets both values aside.
        s.inner.set_aside("Hideout", "a.b", "kept").unwrap();
        assert_eq!(
            retired(&s.inner),
            [
                ("token".to_string(), "newer".to_string()),
                (
                    "token".to_string(),
                    "value of Hideout/a.b/token".to_string()
                ),
            ]
        );
        assert_eq!(s.inner.0.len(), 2);

        // A removal that left the name there.
        let mut s = Meddled {
            inner: distinct(&["Hideout/a.b/token"]),
            after_write: None,
            delete_does_nothing: true,
        };
        let why = move_aside(&mut s, "Hideout", "a.b", "kept", new_tag).unwrap_err();
        assert!(why.starts_with("1 "), "{why}");
        assert!(s.inner.0.contains_key("Hideout/a.b/token"));
    }

    #[test]
    fn setting_aside_refuses_a_part_that_would_match_more_than_one_app() {
        for bad in ["", "*", "a*", "a/b", "a\\b", "a\0"] {
            let mut s = store(&["Hideout/a/token", "Hideout/ab/token"]);
            assert!(s.set_aside("Hideout", bad, "kept").is_err(), "{bad:?}");
            assert!(s.set_aside(bad, "a", "kept").is_err(), "{bad:?}");
            assert!(s.set_aside("Hideout", "a", bad).is_err(), "{bad:?}");
            assert_eq!(left(&s), ["Hideout/a/token", "Hideout/ab/token"]);
        }
    }

    /// What must hold: removing an app deletes its retired values too, listing names them, a
    /// retired value counts as saved earlier, and both places are tried when one fails.
    #[test]
    fn removing_listing_and_the_earlier_line_cover_retired_names() {
        let mut s = full();
        s.set_aside("Hideout", "a.b", "kept").unwrap();
        let listed = s.names("Hideout", "a.b")().unwrap();
        assert_eq!(listed.len(), OLDER.len() + 1, "{listed:?}");
        let only_retired: Vec<String> = listed
            .iter()
            .filter(|n| n.starts_with(RETIRED))
            .cloned()
            .collect();
        for current in [None, Some("kept")] {
            assert!(saved_earlier(
                &only_retired,
                "Hideout",
                "a.b",
                current,
                "token"
            ));
        }
        assert!(!saved_earlier(
            &only_retired,
            "Hideout",
            "a.b",
            None,
            "unsaved"
        ));
        assert!(!saved_earlier(
            &only_retired,
            "Hideout.00",
            "a.b",
            None,
            "token"
        ));
        // A value under `@<addition>/` that was set aside is found by its name.
        let one = vec![format!("{RETIRED}0000000000000000/@0f/pw")];
        assert!(saved_earlier(&one, "Hideout", "a.b", Some("0f"), "pw"));
        s.remove_all("Hideout", "a.b").unwrap();
        let mut others: Vec<&str> = NOT_THIS_APPS.to_vec();
        others.sort();
        assert_eq!(left(&s), others);

        for failing in 0..2 {
            let mut asked = Vec::new();
            let result = both_prefixes("Hideout", "a.b", |p| {
                asked.push(p.to_string());
                if asked.len() == failing + 1 {
                    Err("no".into())
                } else {
                    Ok(())
                }
            });
            assert_eq!(result, Err("no".to_string()));
            assert_eq!(asked, ["Hideout/a.b/", "Hideout-retired/a.b/"]);
        }
    }

    /// What must hold: a wiped copy is all zeros over the length given and no further.
    #[cfg(windows)]
    #[test]
    fn a_wipe_zeroes_exactly_the_bytes_it_is_given() {
        let mut blob = [7u8; 6];
        // SAFETY: four of the six bytes of a live local buffer.
        unsafe { wipe(blob.as_mut_ptr(), 4) };
        assert_eq!(blob, [0, 0, 0, 0, 7, 7]);
        // SAFETY: a null pointer is left alone.
        unsafe { wipe(std::ptr::null_mut(), 4) };
    }

    #[test]
    fn remove_all_refuses_a_part_that_would_match_more_than_one_module() {
        for bad in ["", "*", "a*", "a/b", "a\\b", "a\0"] {
            let mut s = store(&["Hideout/a/token", "Hideout/ab/token"]);
            assert!(s.remove_all("Hideout", bad).is_err(), "{bad:?}");
            assert!(s.remove_all(bad, "a").is_err(), "{bad:?}");
            assert_eq!(s.0.len(), 2, "{bad:?}");
            assert!(!whole(bad));
        }
    }
}

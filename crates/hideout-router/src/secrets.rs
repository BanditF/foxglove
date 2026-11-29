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
    /// older version declared, and names of an earlier addition). Other modules' and other
    /// roots' secrets are never touched.
    fn remove_all(&mut self, root: &str, module: &str) -> Result<(), String>;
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
/// does not use: one saved for another addition, or before additions were recorded.
pub fn saved_earlier(
    listed: &[String],
    root: &str,
    module: &str,
    current: Option<&str>,
    name: &str,
) -> bool {
    let p = prefix(root, module);
    let now = target(root, module, current, name);
    listed.iter().any(|t| {
        *t != now
            && t.strip_prefix(&p).is_some_and(|rest| {
                rest == name
                    || rest
                        .strip_prefix('@')
                        .and_then(|r| r.split_once('/'))
                        .is_some_and(|(_, saved)| saved == name)
            })
    })
}

/// What every credential name of `module` under `root` starts with, and no other module's or
/// root's does (neither holds a `/`).
fn prefix(root: &str, module: &str) -> String {
    format!("{root}/{module}/")
}

/// Whether `part` (a root or a module id) can be asked for as a whole: non-empty, with none of
/// the characters that would widen the match (`*`) or reach another's names (`/`, `\`).
fn whole(part: &str) -> bool {
    !part.is_empty() && !part.contains(['*', '/', '\\', '\0'])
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
        let p = prefix(root, module);
        self.0.retain(|k, _| !k.starts_with(&p));
        Ok(())
    }

    fn names(&self, root: &str, module: &str) -> Listing {
        if !whole(root) || !whole(module) {
            return unlisted("not a module id");
        }
        let p = prefix(root, module);
        let found: Vec<String> = self
            .0
            .keys()
            .filter(|k| k.starts_with(&p))
            .cloned()
            .collect();
        Box::new(move || Ok(found))
    }
}

/// Windows Credential Manager, current user (generic credentials, persisted per user).
#[cfg(windows)]
pub struct CredentialSecrets;

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
impl SecretStore for CredentialSecrets {
    fn get(&self, target: &str) -> Option<String> {
        use windows_sys::Win32::Security::Credentials::{
            CredFree, CredReadW, CREDENTIALW, CRED_TYPE_GENERIC,
        };
        let name = wide(target);
        let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: `name` is NUL-terminated and outlives the call; `cred` is freed below.
        let ok = unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred) };
        if ok == 0 || cred.is_null() {
            return None;
        }
        // SAFETY: CredReadW succeeded, so `cred` points at a credential with a blob of
        // `CredentialBlobSize` bytes until CredFree.
        let value = unsafe {
            let c = &*cred;
            let blob = if c.CredentialBlob.is_null() {
                &[][..]
            } else {
                std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize)
            };
            let v = String::from_utf8(blob.to_vec()).ok();
            CredFree(cred as *const _);
            v
        };
        value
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
        let mut blob = v.as_bytes().to_vec();
        let mut user = wide("Hideout");
        // SAFETY: all-zero is a valid CREDENTIALW (null pointers, zero sizes).
        let mut cred: CREDENTIALW = unsafe { std::mem::zeroed() };
        cred.Type = CRED_TYPE_GENERIC;
        cred.TargetName = name.as_mut_ptr();
        cred.CredentialBlobSize = blob.len() as u32;
        cred.CredentialBlob = blob.as_mut_ptr();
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
        each_name(&prefix(root, module), |name, _| {
            // SAFETY: `name` is the NUL-terminated name `each_name` holds for this call; the
            // error is read right after the failed call on this thread.
            unsafe {
                if CredDeleteW(name, CRED_TYPE_GENERIC, 0) == 0 && GetLastError() != ERROR_NOT_FOUND
                {
                    failed = Some(std::io::Error::last_os_error().to_string());
                }
            }
        })?;
        failed.map_or(Ok(()), Err)
    }

    fn names(&self, root: &str, module: &str) -> Listing {
        if !whole(root) || !whole(module) {
            return unlisted("not a module id");
        }
        let p = prefix(root, module);
        Box::new(move || {
            let mut found = Vec::new();
            each_name(&p, |_, name| found.push(name.to_string()))?;
            Ok(found)
        })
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
                if name.starts_with(p) {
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

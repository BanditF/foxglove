//! Profiles for the overlay's look and behaviour (docs/profiles.md, the Planner's default:
//! profiles may override it). KeyPeek's `settings.ini` stays the base and keeps its format;
//! a profile stores only the INI values it changes, in the store's profiled `[overlay]`.
//!
//! - Effective overlay settings = `settings.ini` with the active profile's values on top.
//! - Saving while a profile is active writes the differences into that profile and leaves
//!   `settings.ini` as it is; with no profile, `settings.ini` as before.
//! - The display (`monitor`) belongs to the machine and is never overridden.
//! - One layer's colour can be saved from outside the overlay window ([`set_layer_colour`]):
//!   into the settings as saved now, and into the window's own copy ([`take_outside`]), so an
//!   open Settings window doesn't save the old colour over it.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use crate::settings::{Settings, ThemeColor};
use crate::ui_wake::UiWake;

/// The layers with a colour of their own; the last one's covers the layers above it too.
pub type LayerColours = [ThemeColor; 8];

/// Held while the overlay's settings are saved, so a window's save and a single colour's
/// read and write can't cross.
static WRITING: Mutex<()> = Mutex::new(());

/// Layer colours saved from outside the overlay window that it hasn't taken yet, each with the
/// profile it was saved under.
static OUTSIDE: Mutex<BTreeMap<usize, (Option<String>, ThemeColor)>> = Mutex::new(BTreeMap::new());

/// Wakes the overlay window, once it runs.
static WAKE: OnceLock<UiWake> = OnceLock::new();

/// Keys a profile never overrides.
const MACHINE: &[&str] = &["settings.monitor"];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Overrides {
    /// `section.key` -> the INI value.
    values: BTreeMap<String, String>,
}

fn temp_ini() -> std::path::PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "foxglove-overlay-{}-{}.ini",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ))
}

/// A Settings value as `section.key` -> INI value (through KeyPeek's own writer).
fn pairs(s: &Settings) -> BTreeMap<String, String> {
    let path = temp_ini();
    let mut out = BTreeMap::new();
    if s.save_to_file(&path).is_ok() {
        if let Ok(ini) = ini::Ini::load_from_file(&path) {
            for (section, props) in ini.iter() {
                for (k, v) in props.iter() {
                    out.insert(format!("{}.{k}", section.unwrap_or("")), v.to_string());
                }
            }
        }
    }
    let _ = std::fs::remove_file(path);
    out
}

/// Settings from `section.key` pairs (through KeyPeek's own reader).
fn from_pairs(values: &BTreeMap<String, String>) -> Option<Settings> {
    let mut ini = ini::Ini::new();
    for (key, v) in values {
        let (section, k) = key.split_once('.')?;
        ini.with_section(Some(section)).set(k, v.as_str());
    }
    let path = temp_ini();
    ini.write_to_file(&path).ok()?;
    let s = Settings::load_from_file(&path);
    let _ = std::fs::remove_file(path);
    s
}

/// The base settings with the active profile's overlay values on top.
pub fn effective(base: Settings) -> Settings {
    let over: Overrides = super::store::section(STORE_OWNER, "overlay")
        .try_load()
        .unwrap_or_default();
    overridden(&base, over).unwrap_or(base)
}

/// `base` with a profile's values on top; `None` if they can't be applied.
fn overridden(base: &Settings, over: Overrides) -> Option<Settings> {
    if over.values.is_empty() {
        return Some(base.clone());
    }
    let mut values = pairs(base);
    for (k, v) in over.values {
        if !MACHINE.contains(&k.as_str()) {
            values.insert(k, v);
        }
    }
    from_pairs(&values)
}

/// `settings.ini` and the active profile's values, as saved now. `Err` when one that is there
/// can't be read: nothing else is ever saved in its place.
fn stored() -> std::io::Result<(Settings, Overrides)> {
    let own = Settings::config_file_path().filter(|p| p.try_exists().unwrap_or(true));
    let base = match own {
        Some(path) => Settings::load_from_file(&path)
            .ok_or_else(|| std::io::Error::other(format!("can't read {}", path.display())))?,
        // Nothing of Foxglove's own yet: what the app starts with.
        None => Settings::load().unwrap_or_default(),
    };
    let over = super::store::section(STORE_OWNER, "overlay")
        .load()
        .map_err(std::io::Error::other)?
        .unwrap_or_default();
    Ok((base, over))
}

/// The layers' colours as saved for the active profile; `None` while they can't be read.
pub fn layer_colours() -> Option<LayerColours> {
    let (base, over) = stored().ok()?;
    Some(recoloured(base.theme.layer_colors, &over))
}

fn recoloured(mut colours: LayerColours, over: &Overrides) -> LayerColours {
    for (i, colour) in colours.iter_mut().enumerate() {
        let theirs = over.values.get(&format!("settings.layer_color_{i}"));
        if let Some(theirs) = theirs.and_then(|v| v.parse().ok()) {
            *colour = theirs;
        }
    }
    colours
}

/// Saves one layer's colour (its opacity stays): the settings are read as saved now, that
/// colour alone is changed, and they go through [`save`]'s own path.
pub fn set_layer_colour(layer: usize, [r, g, b]: [u8; 3]) -> std::io::Result<()> {
    {
        let _writing = super::services::lock_or_reset(&WRITING);
        let (base, over) = stored()?;
        let mut settings = overridden(&base, over)
            .ok_or_else(|| std::io::Error::other("can't apply the profile's settings"))?;
        let slot = settings
            .theme
            .layer_colors
            .get_mut(layer)
            .ok_or_else(|| std::io::Error::other("no such layer"))?;
        let colour = ThemeColor::new(r, g, b, slot.a);
        *slot = colour;
        write(&settings)?;
        let profile = super::store::cached_profiles().1;
        super::services::lock_or_reset(&OUTSIDE).insert(layer, (profile, colour));
    }
    if let Some(wake) = WAKE.get() {
        wake.request_repaint();
    }
    Ok(())
}

/// Puts the colours saved from outside into the overlay window's settings, the ones in use and
/// the ones being edited; its other edits stay.
pub fn take_outside(active: &mut Settings, draft: &mut Settings) {
    let taken = std::mem::take(&mut *super::services::lock_or_reset(&OUTSIDE));
    if !taken.is_empty() {
        put(&taken, active);
        put(&taken, draft);
    }
}

fn put(colours: &BTreeMap<usize, (Option<String>, ThemeColor)>, into: &mut Settings) {
    if colours.is_empty() {
        return;
    }
    let profile = super::store::cached_profiles().1;
    for (layer, (theirs, colour)) in colours {
        if *theirs == profile {
            if let Some(slot) = into.theme.layer_colors.get_mut(*layer) {
                *slot = *colour;
            }
        }
    }
}

/// Saves the overlay settings: into the active profile as differences from `settings.ini`,
/// or into `settings.ini` when no profile is active.
pub fn save(active: &Settings) -> std::io::Result<()> {
    let recolours = {
        let _writing = super::services::lock_or_reset(&WRITING);
        let mut settings = active.clone();
        // Saved from outside since the window last took them: they are newer than its copy.
        put(&super::services::lock_or_reset(&OUTSIDE), &mut settings);
        let recolours = layer_colours() != Some(settings.theme.layer_colors);
        write(&settings)?;
        recolours
    };
    if recolours {
        super::keyboard_settings::layers_changed();
    }
    Ok(())
}

/// [`save`], with [`WRITING`] held.
fn write(active: &Settings) -> std::io::Result<()> {
    if super::store::cached_profiles().1.is_none() {
        return active.save();
    }
    // The display belongs to the machine, not the profile: it goes to settings.ini (where
    // `effective` reads it) even with a profile active, so a chosen or dragged-to display stays.
    let mut base_settings = Settings::load().unwrap_or_default();
    if base_settings.monitor != active.monitor {
        base_settings.monitor = active.monitor.clone();
        base_settings.save()?;
    }
    let base = pairs(&base_settings);
    let values = pairs(active)
        .into_iter()
        .filter(|(k, v)| !MACHINE.contains(&k.as_str()) && base.get(k) != Some(v))
        .collect();
    super::store::section(STORE_OWNER, "overlay").save(&Overrides { values })
}

static GENERATION: AtomicU64 = AtomicU64::new(0);
static WATCH: OnceLock<()> = OnceLock::new();

/// Call every frame: true once after each profile switch (the overlay then reloads its
/// settings). The first call starts listening and asks for a repaint on each switch.
pub fn switched(ctx: &egui::Context, seen: &mut u64) -> bool {
    WATCH.get_or_init(|| {
        let _ = WAKE.set(UiWake::from_ctx(ctx));
        let subscribe = || super::devices::bus().facts().subscribe("profile.active");
        let changes = super::services::First::new(subscribe());
        let ctx = ctx.clone();
        // Supervised (#587); a restart subscribes again.
        let _ = super::services::spawn_supervised("overlay-profile", move || {
            for _ in changes.take_or(subscribe) {
                GENERATION.fetch_add(1, Ordering::Relaxed);
                ctx.request_repaint();
                super::keyboard_settings::layers_changed();
            }
        });
    });
    let now = GENERATION.load(Ordering::Relaxed);
    let changed = now != *seen;
    *seen = now;
    changed
}

/// The feature that owns this file's store sections.
const STORE_OWNER: &str = "foxglove.overlay";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_through_pairs() {
        let s = Settings {
            size: 77,
            timeout: 1234,
            ..Settings::default()
        };
        let p = pairs(&s);
        assert_eq!(p.get("settings.size").map(String::as_str), Some("77"));
        assert!(from_pairs(&p) == Some(s));
    }

    #[test]
    fn a_profile_carries_the_overlay_opacity() {
        let s = Settings {
            opacity: 45,
            ..Settings::default()
        };
        let p = pairs(&s);
        assert_eq!(p.get("settings.opacity").map(String::as_str), Some("45"));
        assert!(from_pairs(&p).is_some_and(|back| back.opacity == 45));
        // Zero is allowed (hidden); out of range in a hand-edited file is clamped.
        let mut low = p.clone();
        low.insert("settings.opacity".into(), "0".into());
        assert_eq!(from_pairs(&low).map(|s| s.opacity), Some(0));
        low.insert("settings.opacity".into(), "250".into());
        assert_eq!(from_pairs(&low).map(|s| s.opacity), Some(100));
        // Missing (an older settings.ini): the look it always had.
        let mut old = p;
        old.remove("settings.opacity");
        assert_eq!(from_pairs(&old).map(|s| s.opacity), Some(100));
    }

    #[test]
    fn a_fresh_config_starts_the_overlay_at_the_detent() {
        let fresh = Settings::default();
        assert_eq!(fresh.opacity, 20);
        // The key labels follow it.
        assert!(fresh.label_opacity.is_none());
        // Saved, it keeps 20 rather than reading back as an older file.
        assert!(from_pairs(&pairs(&fresh)).is_some_and(|back| back.opacity == 20));
    }

    #[test]
    fn a_profile_carries_the_label_opacity_or_following() {
        let own = Settings {
            label_opacity: Some(80),
            ..Settings::default()
        };
        let p = pairs(&own);
        assert_eq!(
            p.get("settings.label_opacity").map(String::as_str),
            Some("80")
        );
        assert!(from_pairs(&p).is_some_and(|back| back.label_opacity == Some(80)));
        // Following is written out too, so a profile that follows overrides a base that doesn't.
        let follows = pairs(&Settings::default());
        assert_eq!(
            follows.get("settings.label_opacity").map(String::as_str),
            Some("follow")
        );
        let mut values = p;
        values.insert("settings.label_opacity".into(), "follow".into());
        assert!(from_pairs(&values).is_some_and(|back| back.label_opacity.is_none()));
        // Missing (an older settings.ini): follows.
        values.remove("settings.label_opacity");
        assert!(from_pairs(&values).is_some_and(|back| back.label_opacity.is_none()));
    }

    /// The one test that writes this process's `settings.ini` through [`save`].
    #[test]
    fn one_layers_colour_is_saved_and_an_open_window_does_not_undo_it() {
        let _dir = crate::foxglove::store::test_config_dir();
        let mut base = Settings::default();
        base.theme.layer_colors[1].a = 90;
        base.save().unwrap();
        // What an open Settings window holds, read before the other write.
        let mut active = Settings::load().unwrap();
        let mut draft = active.clone();
        draft.size = 81;
        draft.theme.layer_colors[2] = ThemeColor::new(9, 9, 9, 239);

        set_layer_colour(1, [1, 2, 3]).unwrap();
        let saved = Settings::load().unwrap();
        assert_eq!(saved.theme.layer_colors[1], ThemeColor::new(1, 2, 3, 90));
        assert_eq!(saved.theme.layer_colors[2], base.theme.layer_colors[2]);
        assert_eq!(layer_colours(), Some(saved.theme.layer_colors));
        assert!(set_layer_colour(8, [0, 0, 0]).is_err());

        // The window saves before it has taken the colour: the colour stays.
        save(&active).unwrap();
        assert_eq!(Settings::load().unwrap().theme.layer_colors[1].g, 2);

        // It takes it, keeping its own unsaved edits.
        take_outside(&mut active, &mut draft);
        for s in [&active, &draft] {
            assert_eq!(s.theme.layer_colors[1], ThemeColor::new(1, 2, 3, 90));
        }
        assert_eq!((draft.size, draft.theme.layer_colors[2].r), (81, 9));
        save(&draft).unwrap();
        let saved = Settings::load().unwrap();
        assert_eq!((saved.size, saved.theme.layer_colors[1].b), (81, 3));
        assert_eq!(saved.theme.layer_colors[2].r, 9);

        // Once taken, the window's own later choice wins.
        draft.theme.layer_colors[1] = ThemeColor::new(4, 5, 6, 90);
        save(&draft).unwrap();
        assert_eq!(Settings::load().unwrap().theme.layer_colors[1].r, 4);

        // A file that can't be read is left as it is.
        let path = Settings::config_file_path().unwrap();
        std::fs::write(&path, "[broken").unwrap();
        assert!(set_layer_colour(1, [7, 7, 7]).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[broken");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_profiles_layer_colour_is_read_over_the_base() {
        let base = ThemeColor::new(1, 1, 1, 239);
        let over = Overrides {
            values: [
                ("settings.layer_color_7".to_string(), "2,3,4,5".to_string()),
                ("settings.layer_color_0".to_string(), "broken".to_string()),
            ]
            .into(),
        };
        let colours = recoloured([base; 8], &over);
        assert_eq!(colours[7], ThemeColor::new(2, 3, 4, 5));
        assert_eq!(colours[0], base);
    }

    #[test]
    fn machine_keys_are_never_overridden() {
        assert!(MACHINE.contains(&"settings.monitor"));
    }
}

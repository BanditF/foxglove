//! Free graphics memory for the whole card, the same on every GPU maker with no vendor tool:
//! the adapter's dedicated memory (DXGI's `DedicatedVideoMemory`, the adapter with the most)
//! minus what every process uses of it now (Windows' "GPU Adapter Memory" counter, `Dedicated
//! Usage`, summed over the instances of that adapter's LUID).
//!
//! DXGI's own per-process `Budget − CurrentUsage` is not used: On-call measured it at 25,120 MB
//! "free" with qwen4 loaded and 4,429 MB really free (a3-engine-footprint.md). Anything that
//! can't be read is None, never 0: an unknown reading counts as fitting (Thicket's rule).

/// An adapter's LUID as the counter names it: `luid_0x<high>_0x<low>`, eight hex digits each.
pub fn luid_prefix(high: i32, low: u32) -> String {
    format!("luid_0x{:08x}_0x{:08x}", high as u32, low)
}

/// Free MiB from the adapter's dedicated bytes and the counter's `(instance, bytes used)`
/// items: the items of this LUID summed. None when no item is the adapter's (no reading).
pub fn free_from(dedicated: u64, prefix: &str, items: &[(String, u64)]) -> Option<u64> {
    let prefix = prefix.to_ascii_lowercase();
    let mut used = None;
    for (name, bytes) in items {
        let name = name.to_ascii_lowercase();
        let ours = name == prefix || name.starts_with(&format!("{prefix}_"));
        if ours {
            used = Some(used.unwrap_or(0u64).saturating_add(*bytes));
        }
    }
    if dedicated == 0 {
        return None;
    }
    Some(dedicated.saturating_sub(used?) / (1024 * 1024))
}

/// Free graphics memory in MiB, or None.
#[cfg(windows)]
pub fn free_mib() -> Option<u64> {
    let (dedicated, high, low) = adapter()?;
    free_from(
        dedicated,
        &luid_prefix(high, low),
        &counter::dedicated_usage()?,
    )
}

/// Free graphics memory in MiB: not known off Windows.
#[cfg(not(windows))]
pub fn free_mib() -> Option<u64> {
    None
}

/// The hardware adapter with the most dedicated memory: its bytes and LUID (high, low).
#[cfg(windows)]
fn adapter() -> Option<(u64, i32, u32)> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
    };
    // SAFETY: plain COM factory and enumeration calls; every result is checked.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut best: Option<(u64, i32, u32)> = None;
        let mut i = 0;
        while let Ok(adapter) = factory.EnumAdapters1(i) {
            i += 1;
            let Ok(desc) = adapter.GetDesc1() else {
                continue;
            };
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let dedicated = desc.DedicatedVideoMemory as u64;
            if best.is_none_or(|(d, _, _)| dedicated > d) {
                best = Some((
                    dedicated,
                    desc.AdapterLuid.HighPart,
                    desc.AdapterLuid.LowPart,
                ));
            }
        }
        best.filter(|(d, _, _)| *d > 0)
    }
}

#[cfg(windows)]
mod counter {
    use windows_sys::Win32::System::Performance::{
        PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
        PdhOpenQueryW, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_LARGE, PDH_MORE_DATA,
    };

    /// The most counter items read.
    const MAX_ITEMS: u32 = 1024;

    /// Every `\GPU Adapter Memory(*)\Dedicated Usage` item: (instance name, bytes). One
    /// sample: the counter is a level, not a rate.
    pub fn dedicated_usage() -> Option<Vec<(String, u64)>> {
        let path: Vec<u16> = "\\GPU Adapter Memory(*)\\Dedicated Usage\0"
            .encode_utf16()
            .collect();
        // SAFETY: a query of our own, closed on every path; the buffer is sized by PDH's own
        // first answer and read only within the item count it gives.
        unsafe {
            let mut q = std::mem::zeroed();
            if PdhOpenQueryW(std::ptr::null(), 0, &mut q) != 0 {
                return None;
            }
            let out = (|| {
                let mut c = std::mem::zeroed();
                if PdhAddEnglishCounterW(q, path.as_ptr(), 0, &mut c) != 0 {
                    return None;
                }
                if PdhCollectQueryData(q) != 0 {
                    return None;
                }
                let (mut size, mut count) = (0u32, 0u32);
                let first = PdhGetFormattedCounterArrayW(
                    c,
                    PDH_FMT_LARGE,
                    &mut size,
                    &mut count,
                    std::ptr::null_mut(),
                );
                if first != PDH_MORE_DATA || size == 0 || count > MAX_ITEMS {
                    return None;
                }
                // u64 words keep the items aligned.
                let mut buf = vec![0u64; (size as usize).div_ceil(8)];
                let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
                if PdhGetFormattedCounterArrayW(c, PDH_FMT_LARGE, &mut size, &mut count, items) != 0
                {
                    return None;
                }
                let items = std::slice::from_raw_parts(items, count.min(MAX_ITEMS) as usize);
                let mut out = Vec::with_capacity(items.len());
                for it in items {
                    if it.szName.is_null() || it.FmtValue.CStatus != 0 {
                        continue;
                    }
                    let mut n = 0;
                    while n < 256 && *it.szName.add(n) != 0 {
                        n += 1;
                    }
                    let name = String::from_utf16_lossy(std::slice::from_raw_parts(it.szName, n));
                    let v = it.FmtValue.Anonymous.largeValue;
                    if v >= 0 {
                        out.push((name, v as u64));
                    }
                }
                Some(out)
            })();
            PdhCloseQuery(q);
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1024 * 1024;

    #[test]
    fn the_luid_is_written_as_the_counter_names_it() {
        assert_eq!(luid_prefix(0, 0xD1B4), "luid_0x00000000_0x0000d1b4");
        assert_eq!(luid_prefix(-1, 1), "luid_0xffffffff_0x00000001");
    }

    #[test]
    fn free_is_the_cards_memory_less_every_process_on_that_adapter() {
        let ours = luid_prefix(0, 0xD1B4);
        let items = vec![
            (
                "luid_0x00000000_0x0000D1B4_phys_0".to_string(),
                27_000 * MIB,
            ),
            ("luid_0x00000000_0x0000D1B4_phys_1".to_string(), 1_100 * MIB),
            // Another adapter, and one whose LUID only starts like ours.
            ("luid_0x00000000_0x0000AAAA_phys_0".to_string(), 9_000 * MIB),
            (
                "luid_0x00000000_0x0000D1B45_phys_0".to_string(),
                9_000 * MIB,
            ),
        ];
        assert_eq!(free_from(32_607 * MIB, &ours, &items), Some(4_507));
        // Used beyond the card (a stale sample): 0 free, a real reading.
        assert_eq!(free_from(1_000 * MIB, &ours, &items), Some(0));
        // No item of this adapter: no reading, never 0.
        assert_eq!(free_from(32_607 * MIB, &luid_prefix(0, 1), &items), None);
        assert_eq!(free_from(0, &ours, &items), None);
        // Nothing in use on it at all is a reading: the whole card.
        let idle = vec![("luid_0x00000000_0x0000d1b4_phys_0".to_string(), 0)];
        assert_eq!(free_from(32_607 * MIB, &ours, &idle), Some(32_607));
    }
}

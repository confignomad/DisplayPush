// Graphics card readings, straight from Windows. These are the sources Task
// Manager uses, so any recent NVIDIA, AMD or Intel card works, without
// administrator rights or other programs.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;

use windows::core::{w, PCWSTR, PWSTR};
use windows::Wdk::Graphics::Direct3D::{
    D3DKMTCloseAdapter, D3DKMTOpenAdapterFromLuid, D3DKMTQueryAdapterInfo,
    D3DKMT_ADAPTER_PERFDATA, D3DKMT_CLOSEADAPTER, D3DKMT_OPENADAPTERFROMLUID,
    D3DKMT_QUERYADAPTERINFO, KMTQAITYPE_ADAPTERPERFDATA,
};
use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY,
    PDH_MORE_DATA,
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GpuReadings {
    /// 0 to 100.
    pub usage: Option<f32>,
    /// Share of the card's own memory in use, 0 to 100.
    pub memory: Option<f32>,
    pub temp_c: Option<f32>,
}

/// The card with the most memory of its own, which is the one for games when
/// there's also a small one inside the processor.
pub struct Gpu {
    pub name: String,
    memory: u64,
    /// How Windows spells the card in counter names.
    tag: String,
    adapter: u32,
    query: PDH_HQUERY,
    usage: PDH_HCOUNTER,
    used: PDH_HCOUNTER,
}

impl Gpu {
    /// Keep it on the thread that opened it.
    pub fn open() -> Option<Self> {
        let (name, memory, luid) = largest()?;
        // SAFETY: plain Windows calls. Each value lives through its call, and
        // `drop` closes what's opened here.
        unsafe {
            let mut open = D3DKMT_OPENADAPTERFROMLUID { AdapterLuid: luid, ..Default::default() };
            if D3DKMTOpenAdapterFromLuid(&mut open).is_err() {
                open.hAdapter = 0; // no temperature, but the rest still works
            }
            let mut gpu = Self {
                name,
                memory,
                tag: format!("luid_0x{:08x}_0x{:08x}_", luid.HighPart, luid.LowPart),
                adapter: open.hAdapter,
                query: PDH_HQUERY::default(),
                usage: PDH_HCOUNTER::default(),
                used: PDH_HCOUNTER::default(),
            };
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut gpu.query) != 0 {
                return None;
            }
            let add = |path, counter| PdhAddEnglishCounterW(gpu.query, path, 0, counter);
            let (mut usage, mut used) = (PDH_HCOUNTER::default(), PDH_HCOUNTER::default());
            add(w!(r"\GPU Engine(*)\Utilization Percentage"), &mut usage);
            add(w!(r"\GPU Adapter Memory(*)\Dedicated Usage"), &mut used);
            (gpu.usage, gpu.used) = (usage, used);
            // Usage is the change between two looks, so this is the first.
            PdhCollectQueryData(gpu.query);
            Some(gpu)
        }
    }

    pub fn read(&mut self) -> GpuReadings {
        // SAFETY: the query stays open until `drop`.
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return GpuReadings { temp_c: self.temperature(), ..Default::default() };
        }
        let used: Option<f64> = values(self.used).map(|all| {
            all.iter().filter(|(name, _)| name.contains(&self.tag)).map(|(_, v)| v).sum()
        });
        GpuReadings {
            usage: values(self.usage).and_then(|all| busiest(&all, &self.tag)),
            memory: used
                .filter(|_| self.memory > 0)
                .map(|used| (used / self.memory as f64 * 100.0).clamp(0.0, 100.0) as f32),
            temp_c: self.temperature(),
        }
    }

    fn temperature(&self) -> Option<f32> {
        if self.adapter == 0 {
            return None;
        }
        let mut data = D3DKMT_ADAPTER_PERFDATA::default();
        let mut ask = D3DKMT_QUERYADAPTERINFO {
            hAdapter: self.adapter,
            Type: KMTQAITYPE_ADAPTERPERFDATA,
            pPrivateDriverData: (&raw mut data).cast::<c_void>(),
            PrivateDriverDataSize: size_of::<D3DKMT_ADAPTER_PERFDATA>() as u32,
        };
        // SAFETY: `data` is as big as the size passed along.
        unsafe { D3DKMTQueryAdapterInfo(&mut ask) }.ok().ok()?;
        // In tenths of a degree. Cards that don't share it say 0.
        let celsius = data.Temperature as f32 / 10.0;
        (1.0..150.0).contains(&celsius).then_some(celsius)
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        // SAFETY: both were opened in `open` and aren't used after this.
        unsafe {
            PdhCloseQuery(self.query);
            if self.adapter != 0 {
                let _ = D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: self.adapter });
            }
        }
    }
}

/// Name, memory and Windows' ID of the card with the most memory.
fn largest() -> Option<(String, u64, LUID)> {
    let mut best: Option<(String, u64, LUID)> = None;
    // SAFETY: plain COM calls. DXGI needs no setup on this thread.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        for i in 0.. {
            let Ok(adapter) = factory.EnumAdapters1(i) else { break };
            let Ok(about) = adapter.GetDesc1() else { continue };
            if about.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let memory = about.DedicatedVideoMemory as u64;
            if best.as_ref().is_none_or(|(_, most, _)| memory > *most) {
                let end = about.Description.iter().position(|c| *c == 0).unwrap_or(0);
                let name = String::from_utf16_lossy(&about.Description[..end]);
                best = Some((name, memory, about.AdapterLuid));
            }
        }
    }
    best
}

/// A card has separate parts for 3D, video, copying and so on. Like Task
/// Manager, this adds up all programs for each part and takes the busiest.
fn busiest(all: &[(String, f64)], tag: &str) -> Option<f32> {
    let mut parts: HashMap<&str, f64> = HashMap::new();
    for (name, value) in all {
        // "pid_42_luid_0x00000000_0x0000d1b2_phys_0_eng_3_engtype_videodecode"
        if let Some((_, part)) = name.split_once(tag) {
            *parts.entry(part).or_default() += value;
        }
    }
    parts.values().copied().reduce(f64::max).map(|v| v.clamp(0.0, 100.0) as f32)
}

/// Every entry of a counter, with its name in lowercase.
fn values(counter: PDH_HCOUNTER) -> Option<Vec<(String, f64)>> {
    let (mut bytes, mut count) = (0u32, 0u32);
    // SAFETY: the first call only asks how much room is needed. The second
    // gets that much, and the names it points to are inside that same room.
    unsafe {
        let asked =
            PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, None);
        if asked != PDH_MORE_DATA {
            return None;
        }
        let mut room = vec![0u64; (bytes as usize).div_ceil(8)]; // u64 for alignment
        let items = room.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        let got = PdhGetFormattedCounterArrayW(
            counter,
            PDH_FMT_DOUBLE,
            &mut bytes,
            &mut count,
            Some(items),
        );
        if got != 0 {
            return None;
        }
        let items = std::slice::from_raw_parts(items, count as usize);
        let name = |p: PWSTR| p.to_string().unwrap_or_default().to_lowercase();
        // A program that just closed has no valid value.
        let valid = items.iter().filter(|i| i.FmtValue.CStatus <= 1);
        Some(valid.map(|i| (name(i.szName), i.FmtValue.Anonymous.doubleValue)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_is_the_busiest_part_of_the_right_card() {
        let tag = "luid_0x00000000_0x0000d1b2_";
        let entry = |pid, card: &str, part, v| (format!("pid_{pid}_{card}phys_0_{part}"), v);
        let all = [
            entry(1, tag, "eng_0_engtype_3d", 20.0),
            entry(2, tag, "eng_0_engtype_3d", 15.0),
            entry(1, tag, "eng_4_engtype_videodecode", 30.0),
            entry(1, "luid_0x00000000_0x0000ffff_", "eng_0_engtype_3d", 99.0),
        ];
        assert_eq!(busiest(&all, tag), Some(35.0));
        assert_eq!(busiest(&all, "luid_0x1_0x1_"), None);
    }

    /// `cargo test --release this_pcs_card -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn reads_this_pcs_card() {
        let mut gpu = Gpu::open().unwrap();
        println!("{}, {} MB", gpu.name, gpu.memory / 1024 / 1024);
        for _ in 0..5 {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let start = std::time::Instant::now();
            let r = gpu.read();
            println!("{r:?}, took {:.1} ms", start.elapsed().as_secs_f64() * 1000.0);
        }
    }
}

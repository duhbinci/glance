//! Graphics card figures of any brand, from the sources Task Manager uses: DXGI for the card,
//! the "GPU Engine" and "GPU Adapter Memory" performance counters for load and memory, and the
//! display driver's own report for the temperature.
#![allow(unsafe_code)]

use std::collections::HashMap;
use std::ffi::c_void;

use windows::Wdk::Graphics::Direct3D::{
    D3DKMT_ADAPTER_PERFDATA, D3DKMT_CLOSEADAPTER, D3DKMT_OPENADAPTERFROMLUID,
    D3DKMT_QUERYADAPTERINFO, D3DKMTCloseAdapter, D3DKMTOpenAdapterFromLuid, D3DKMTQueryAdapterInfo,
    KMTQAITYPE_ADAPTERPERFDATA,
};
use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
};
use windows::Win32::System::Performance::{
    PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE,
    PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery,
    PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
};
use windows::core::{PCWSTR, w};

use super::system_windows::{GpuReading, wide_to_string};

/// A temperature outside this range is a driver that does not report one.
const TEMPERATURES: std::ops::RangeInclusive<f64> = 1.0..=130.0;

/// The card with the most memory of its own.
struct Card {
    name: String,
    luid: LUID,
    memory: u64,
}

/// Open counters for the main graphics card.
pub(super) struct GpuMeter {
    card: Card,
    query: PDH_HQUERY,
    engines: PDH_HCOUNTER,
    memory: PDH_HCOUNTER,
}

// SAFETY: PDH handles may be used from any thread; `&mut self` keeps the calls apart.
unsafe impl Send for GpuMeter {}

impl GpuMeter {
    /// Opens the counters; `None` without a graphics card or its counters.
    pub(super) fn open() -> Option<Self> {
        let card = main_card()?;
        let mut query = PDH_HQUERY::default();
        // SAFETY: `query` outlives the call.
        if unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &raw mut query) } != 0 {
            return None;
        }
        // From here on dropping the meter closes the query.
        let mut meter = Self {
            card,
            query,
            engines: PDH_HCOUNTER::default(),
            memory: PDH_HCOUNTER::default(),
        };
        meter.engines = meter.add(w!(r"\GPU Engine(*)\Utilization Percentage"))?;
        meter.memory = meter.add(w!(r"\GPU Adapter Memory(*)\Dedicated Usage"))?;
        // Load is a rate, so the first reading needs this one before it.
        // SAFETY: the query is open.
        unsafe { PdhCollectQueryData(meter.query) };
        Some(meter)
    }

    fn add(&self, path: PCWSTR) -> Option<PDH_HCOUNTER> {
        let mut counter = PDH_HCOUNTER::default();
        // SAFETY: the query is open and `path` is a static string.
        let status = unsafe { PdhAddEnglishCounterW(self.query, path, 0, &raw mut counter) };
        (status == 0).then_some(counter)
    }

    pub(super) fn read(&mut self) -> GpuReading {
        // SAFETY: the query is open.
        let fresh = unsafe { PdhCollectQueryData(self.query) } == 0;
        let key = luid_key(self.card.luid);
        let (percent, used) = if fresh {
            (
                busiest_engine(&values(self.engines), &key),
                values(self.memory)
                    .iter()
                    .filter(|(name, _)| belongs(name, &key))
                    .map(|(_, bytes)| *bytes)
                    .reduce(f64::max),
            )
        } else {
            (None, None)
        };
        GpuReading {
            name: Some(self.card.name.clone()),
            percent,
            temperature_c: temperature(self.card.luid),
            // Bytes are whole, positive and far below 2^53.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            vram_used_bytes: used.map(|bytes| bytes.max(0.0) as u64),
            vram_total_bytes: Some(self.card.memory),
        }
    }
}

impl Drop for GpuMeter {
    fn drop(&mut self) {
        // SAFETY: the query was opened in `open` and is not used again.
        unsafe { PdhCloseQuery(self.query) };
    }
}

/// How the counters name an adapter inside their instance names.
fn luid_key(luid: LUID) -> String {
    format!("luid_0x{:08x}_0x{:08x}_", luid.HighPart, luid.LowPart)
}

fn belongs(instance: &str, key: &str) -> bool {
    instance.to_ascii_lowercase().contains(key)
}

/// Load of the busiest engine (3D, video, copy…), each summed over all programs.
fn busiest_engine(values: &[(String, f64)], key: &str) -> Option<f64> {
    let mut engines: HashMap<String, f64> = HashMap::new();
    for (instance, percent) in values {
        let instance = instance.to_ascii_lowercase();
        // pid_1234_luid_0x00000000_0x0000c2f9_phys_0_eng_0_engtype_3d
        if let Some((_, engine)) = instance.split_once(key) {
            *engines.entry(engine.to_string()).or_default() += percent.max(0.0);
        }
    }
    engines
        .into_values()
        .reduce(f64::max)
        .map(|percent| percent.min(100.0))
}

/// Every instance of a counter with its current value.
fn values(counter: PDH_HCOUNTER) -> Vec<(String, f64)> {
    let format = PDH_FMT_DOUBLE;
    let mut bytes = 0u32;
    let mut count = 0u32;
    // SAFETY: a size query without a buffer.
    let status = unsafe {
        PdhGetFormattedCounterArrayW(counter, format, &raw mut bytes, &raw mut count, None)
    };
    if status != PDH_MORE_DATA {
        return Vec::new();
    }
    // The names are stored behind the items, so the buffer is larger than `count` items. Items
    // as the element type give it their alignment.
    let size = size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
    let mut buffer = vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); (bytes as usize).div_ceil(size)];
    // SAFETY: the buffer holds at least `bytes` bytes.
    let status = unsafe {
        PdhGetFormattedCounterArrayW(
            counter,
            format,
            &raw mut bytes,
            &raw mut count,
            Some(buffer.as_mut_ptr()),
        )
    };
    if status != 0 {
        return Vec::new();
    }
    buffer
        .iter()
        .take(count as usize)
        .filter(|item| {
            matches!(
                item.FmtValue.CStatus,
                PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA
            )
        })
        .filter_map(|item| {
            // SAFETY: PDH filled the item: its name points into `buffer`, which is alive, and
            // the value was asked for as a double.
            let (name, value) =
                unsafe { (item.szName.to_string(), item.FmtValue.Anonymous.doubleValue) };
            Some((name.ok()?, value)).filter(|(_, value)| value.is_finite())
        })
        .collect()
}

fn main_card() -> Option<Card> {
    // SAFETY: plain DXGI calls; every interface is released when dropped.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        (0..)
            .map_while(|index| factory.EnumAdapters1(index).ok())
            .filter_map(|adapter| adapter.GetDesc1().ok())
            .filter(|card| card.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0.cast_unsigned() == 0)
            .map(|card| Card {
                name: wide_to_string(&card.Description),
                luid: card.AdapterLuid,
                memory: card.DedicatedVideoMemory as u64,
            })
            .max_by_key(|card| card.memory)
    }
}

/// The temperature in °C from the display driver, where it reports one.
fn temperature(luid: LUID) -> Option<f64> {
    let mut open = D3DKMT_OPENADAPTERFROMLUID {
        AdapterLuid: luid,
        hAdapter: 0,
    };
    let mut data = D3DKMT_ADAPTER_PERFDATA::default();
    // SAFETY: the structures outlive the calls, the size matches, and the adapter is closed.
    let done = unsafe {
        if D3DKMTOpenAdapterFromLuid(&raw mut open).is_err() {
            return None;
        }
        let mut query = D3DKMT_QUERYADAPTERINFO {
            hAdapter: open.hAdapter,
            Type: KMTQAITYPE_ADAPTERPERFDATA,
            pPrivateDriverData: (&raw mut data).cast::<c_void>(),
            PrivateDriverDataSize: u32::try_from(size_of::<D3DKMT_ADAPTER_PERFDATA>()).ok()?,
        };
        let done = D3DKMTQueryAdapterInfo(&raw mut query).is_ok();
        let _ = D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER {
            hAdapter: open.hAdapter,
        });
        done
    };
    // Reported in tenths of a degree.
    let celsius = f64::from(data.Temperature) / 10.0;
    (done && TEMPERATURES.contains(&celsius)).then_some(celsius)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn load_is_the_busiest_engine_of_the_right_card() {
        let key = luid_key(LUID {
            LowPart: 0xC2F9,
            HighPart: 0,
        });
        assert_eq!(key, "luid_0x00000000_0x0000c2f9_");
        let row = |pid: u32, luid: &str, engine: &str, percent: f64| {
            let name = format!("pid_{pid}_luid_0x00000000_{luid}_phys_0_{engine}");
            (name, percent)
        };
        let values = [
            row(1, "0x0000C2F9", "eng_0_engtype_3D", 20.0),
            row(2, "0x0000C2F9", "eng_0_engtype_3D", 15.0),
            row(1, "0x0000C2F9", "eng_4_engtype_VideoDecode", 30.0),
            row(1, "0x0000AAAA", "eng_0_engtype_3D", 90.0),
        ];
        assert_eq!(busiest_engine(&values, &key), Some(35.0));
        assert_eq!(busiest_engine(&values[3..], &key), None);
        let over = [row(1, "0x0000C2F9", "eng_0_engtype_3D", 130.0)];
        assert_eq!(busiest_engine(&over, &key), Some(100.0));
    }

    /// Reads the real card: `cargo test -p glance-helper-core --features modules-windows gpu_live -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs a graphics card"]
    fn gpu_live() {
        let mut meter = GpuMeter::open().expect("a graphics card");
        for _ in 0..3 {
            std::thread::sleep(std::time::Duration::from_secs(1));
            println!("{:?}", meter.read());
        }
    }
}

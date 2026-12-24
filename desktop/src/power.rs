use objc2_core_foundation::{CFRetained, CFString, CFType};
use objc2_foundation::NSProcessInfo;
use serde_json::{json, Value};
use std::{
    os::unix::net::UnixStream,
    ptr::NonNull,
    sync::Mutex,
    time::{Duration, Instant},
};

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOPSCopyPowerSourcesInfo() -> *mut CFType;
    fn IOPSGetProvidingPowerSourceType(info: &CFType) -> *const CFString;
}

#[derive(Clone, Copy, Default)]
pub struct Power {
    source: Option<bool>,
    low: bool,
}

impl Power {
    fn read() -> Self {
        // Copy owns the snapshot. The source string is borrowed from it.
        let source = unsafe {
            NonNull::new(IOPSCopyPowerSourcesInfo()).and_then(|ptr| {
                let info = CFRetained::from_raw(ptr);
                match IOPSGetProvidingPowerSourceType(&info)
                    .as_ref()?
                    .to_string()
                    .as_str()
                {
                    "Battery Power" | "UPS Power" => Some(true),
                    "AC Power" => Some(false),
                    _ => None,
                }
            })
        };
        let low =
            objc2::rc::autoreleasepool(|_| NSProcessInfo::processInfo().isLowPowerModeEnabled());
        Self { source, low }
    }

    pub fn current() -> Self {
        static CACHE: Mutex<Option<(Instant, Power)>> = Mutex::new(None);
        let mut cache = CACHE.lock().unwrap();
        if let Some((at, power)) = *cache {
            if at.elapsed() < Duration::from_secs(30) {
                return power;
            }
        }
        let value = Self::read();
        *cache = Some((Instant::now(), value));
        value
    }

    // Only defer optional work. Enforcement and usage deadlines are independent.
    pub fn quiet_seconds(self) -> u64 {
        if self.low {
            180
        } else if self.source == Some(true) {
            120
        } else {
            60
        }
    }

    pub fn discovery_ms(self) -> u64 {
        if self.low {
            2000
        } else if self.source == Some(true) {
            1200
        } else {
            750
        }
    }
}

#[tauri::command]
pub async fn performance_sample() -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let power = Power::read();
        let helper = UnixStream::connect(crate::socket_path())
            .ok()
            .and_then(|s| fokus::query(s, &json!({"type":"performanceSample"})).ok());
        json!({
            "app": fokus::performance::process_sample(),
            "helper": helper,
            "lowPower": power.low,
            "battery": power.source,
            "browser": crate::website_overlay::scan_state(),
            "tracking": crate::menubar::tracking_state(),
        })
    })
    .await
    .map_err(|e| e.to_string())
}

#[test]
fn optional_checks_back_off_on_battery() {
    let ac = Power::default();
    let battery = Power {
        source: Some(true),
        low: false,
    };
    let low = Power {
        low: true,
        ..battery
    };
    assert!(ac.discovery_ms() < battery.discovery_ms());
    assert!(battery.quiet_seconds() < low.quiet_seconds());
    let _ = Power::read();
}

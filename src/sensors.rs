//! Optional, read-only hardware sensor provider. ACPI thermal zones are not CPU cores.
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

#[derive(Clone, Default)]
pub struct Readings {
    pub cpu_temp: Option<f32>,
    pub acpi_temp: Option<f32>,
    pub physical_core_temps: Vec<(String, f32)>,
    pub gpu_temp: Option<u32>,
    pub gpu_mhz: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Sensor {
    name: String,
    identifier: String,
    sensor_type: String,
    value: Option<f32>,
}

#[derive(Deserialize)]
struct ThermalZone {
    #[serde(rename = "CurrentTemperature")]
    current_temperature: u32,
}

pub struct SensorSampler {
    connection: Option<wmi::WMIConnection>,
    next: Instant,
    cached: Readings,
}

impl SensorSampler {
    pub fn new() -> Self {
        Self { connection: None, next: Instant::now(), cached: Readings::default() }
    }

    pub fn sample(&mut self, enabled: bool) -> Readings {
        if !enabled {
            self.connection = None;
            self.cached = Readings::default();
            self.next = Instant::now();
            return self.cached.clone();
        }
        if Instant::now() < self.next {
            return self.cached.clone();
        }
        self.next = Instant::now() + Duration::from_secs(3);
        if self.connection.is_none() {
            self.connection = ["ROOT\\LibreHardwareMonitor", "ROOT\\OpenHardwareMonitor"]
                .into_iter().find_map(|namespace| wmi::WMIConnection::with_namespace_path(namespace).ok());
        }
        let result = self.connection.as_ref().and_then(|connection| {
            connection.raw_query::<Sensor>(
                "SELECT Name, Identifier, SensorType, Value FROM Sensor WHERE SensorType = 'Temperature' OR SensorType = 'Clock'"
            ).ok()
        });
        if let Some(rows) = result {
            self.cached = collect(rows);
        } else {
            self.connection = None;
            self.cached = Readings::default();
            // Do not repeatedly contact a provider that is not installed.
            self.next = Instant::now() + Duration::from_secs(30);
        }
        if self.cached.cpu_temp.is_none() {
            self.cached.acpi_temp = wmi::WMIConnection::with_namespace_path("ROOT\\WMI").ok()
                .and_then(|c| c.raw_query::<ThermalZone>("SELECT CurrentTemperature FROM MSAcpi_ThermalZoneTemperature").ok())
                .and_then(|zones| zones.into_iter().map(|z| z.current_temperature as f32 / 10.0 - 273.15)
                    .filter(|t| (0.0..=125.0).contains(t)).reduce(f32::max));
        }
        self.cached.clone()
    }
}

fn collect(rows: Vec<Sensor>) -> Readings {
    let mut readings = Readings::default();
    let mut package_temps = Vec::new();
    let mut cores = BTreeMap::new();
    let mut gpu_ids = BTreeSet::new();
    let mut gpu_temp = None;
    let mut gpu_clock = None;
    for row in rows {
        let Some(value) = row.value.filter(|v| v.is_finite()) else { continue; };
        let id = row.identifier.to_ascii_lowercase();
        let name = row.name.to_ascii_lowercase();
        let is_cpu = id.starts_with("/amdcpu/") || id.starts_with("/intelcpu/");
        let is_gpu = id.starts_with("/gpu-amd/") || id.starts_with("/gpu-nvidia/")
            || id.starts_with("/gpu-intel/") || id.starts_with("/atigpu/")
            || id.starts_with("/nvidiagpu/") || id.starts_with("/intelgpu/");
        if is_cpu && row.sensor_type == "Temperature" && (-30.0..=150.0).contains(&value) {
            if name.contains("package") || name.contains("tctl") || name.contains("tdie") {
                package_temps.push(value);
            } else if name.contains("core #") || name.starts_with("core ") && !name.contains("average") && !name.contains("max") {
                // Hardware sensors identify physical cores, sysinfo identifies logical CPUs.
                cores.insert(row.identifier, (row.name, value));
            }
        }
        if is_gpu {
            let group = id.split('/').take(3).collect::<Vec<_>>().join("/");
            gpu_ids.insert(group);
            if row.sensor_type == "Temperature" && name == "gpu core" && (-30.0..=150.0).contains(&value) {
                gpu_temp = Some(value.round().max(0.0) as u32);
            } else if row.sensor_type == "Clock" && name == "gpu core" && (0.0..=10000.0).contains(&value) {
                gpu_clock = Some(value.round() as u32);
            }
        }
    }
    readings.cpu_temp = package_temps.into_iter().reduce(f32::max);
    readings.physical_core_temps = cores.into_values().collect();
    // Avoid attributing sensors from another adapter to a PDH/NVML reading.
    if gpu_ids.len() == 1 {
        readings.gpu_temp = gpu_temp;
        readings.gpu_mhz = gpu_clock;
    }
    readings
}

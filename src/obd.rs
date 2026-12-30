//! The OBD-II services this tool uses, on top of the ELM327 transport.
//!
//! Only the read-mostly services: identity, stored/pending/permanent codes,
//! freeze frame, readiness monitors and live data, plus clear-codes. Nothing
//! here writes to a control module.

use crate::dtc::{self, TroubleCode};
use crate::elm::{payload_after, Elm, ElmError, Result, Transport};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DtcKind {
    Stored,
    Pending,
    Permanent,
}

impl DtcKind {
    pub fn command(self) -> &'static str {
        match self {
            DtcKind::Stored => "03",
            DtcKind::Pending => "07",
            DtcKind::Permanent => "0A",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DtcKind::Stored => "stored",
            DtcKind::Pending => "pending",
            DtcKind::Permanent => "permanent",
        }
    }
}

/// One live-data reading.
#[derive(Debug, Clone)]
pub struct Reading {
    pub key: &'static str,
    pub label: &'static str,
    pub unit: &'static str,
    pub value: f64,
}

pub struct PidDef {
    pub pid: u8,
    pub key: &'static str,
    pub label: &'static str,
    pub unit: &'static str,
    pub bytes: usize,
    pub decode: fn(&[u8]) -> f64,
}

macro_rules! pid {
    ($pid:expr, $key:expr, $label:expr, $unit:expr, $bytes:expr, $decode:expr) => {
        PidDef { pid: $pid, key: $key, label: $label, unit: $unit, bytes: $bytes, decode: $decode }
    };
}

/// The live values the tool knows how to name. Everything else is reported as a
/// raw hex payload rather than a guessed number.
pub const PIDS: &[PidDef] = &[
    pid!(0x04, "load", "Calculated engine load", "%", 1, |b| b[0] as f64 * 100.0 / 255.0),
    pid!(0x05, "coolant", "Coolant temperature", "C", 1, |b| b[0] as f64 - 40.0),
    pid!(0x06, "stft1", "Short term fuel trim bank 1", "%", 1, |b| b[0] as f64 * 100.0 / 128.0 - 100.0),
    pid!(0x07, "ltft1", "Long term fuel trim bank 1", "%", 1, |b| b[0] as f64 * 100.0 / 128.0 - 100.0),
    pid!(0x0B, "map", "Intake manifold pressure", "kPa", 1, |b| b[0] as f64),
    pid!(0x0C, "rpm", "Engine speed", "rpm", 2, |b| ((b[0] as f64) * 256.0 + b[1] as f64) / 4.0),
    pid!(0x0D, "speed", "Vehicle speed", "km/h", 1, |b| b[0] as f64),
    pid!(0x0E, "timing", "Timing advance", "deg", 1, |b| b[0] as f64 / 2.0 - 64.0),
    pid!(0x0F, "iat", "Intake air temperature", "C", 1, |b| b[0] as f64 - 40.0),
    pid!(0x10, "maf", "Mass air flow", "g/s", 2, |b| ((b[0] as f64) * 256.0 + b[1] as f64) / 100.0),
    pid!(0x11, "throttle", "Throttle position", "%", 1, |b| b[0] as f64 * 100.0 / 255.0),
    pid!(0x1F, "runtime", "Time since engine start", "s", 2, |b| (b[0] as f64) * 256.0 + b[1] as f64),
    pid!(0x21, "mil_distance", "Distance travelled with MIL on", "km", 2, |b| (b[0] as f64) * 256.0 + b[1] as f64),
    pid!(0x2F, "fuel", "Fuel tank level", "%", 1, |b| b[0] as f64 * 100.0 / 255.0),
    pid!(0x33, "baro", "Barometric pressure", "kPa", 1, |b| b[0] as f64),
    pid!(0x42, "voltage", "Control module voltage", "V", 2, |b| ((b[0] as f64) * 256.0 + b[1] as f64) / 1000.0),
    pid!(0x46, "ambient", "Ambient air temperature", "C", 1, |b| b[0] as f64 - 40.0),
    pid!(0x51, "fuel_type", "Fuel type", "code", 1, |b| b[0] as f64),
];

pub fn find_pid(key_or_pid: &str) -> Option<&'static PidDef> {
    let needle = key_or_pid.trim().to_ascii_lowercase();
    let pid = u8::from_str_radix(needle.trim_start_matches("0x"), 16).ok();
    PIDS.iter().find(|definition| {
        definition.key.eq_ignore_ascii_case(&needle) || Some(definition.pid) == pid
    })
}

/// What the readiness byte pair says about the emissions monitors.
#[derive(Debug, Clone)]
pub struct Readiness {
    pub mil_on: bool,
    pub stored_code_count: u8,
    pub supported: Vec<&'static str>,
    pub incomplete: Vec<&'static str>,
}

pub struct Obd<T: Transport> {
    pub elm: Elm<T>,
}

impl<T: Transport> Obd<T> {
    pub fn new(elm: Elm<T>) -> Self {
        Obd { elm }
    }

    pub fn vehicle_vin(&mut self) -> Result<String> {
        let lines = self.elm.request("0902")?;
        let mut bytes = Vec::new();
        for line in &lines {
            let raw = crate::elm::hex_bytes(line);
            let start = raw.iter().position(|byte| *byte == 0x49);
            match start {
                Some(position) => {
                    let mut rest = &raw[position + 1..];
                    if rest.first() == Some(&0x02) {
                        rest = &rest[1..];
                    }
                    bytes.extend_from_slice(rest);
                }
                None => bytes.extend_from_slice(&raw),
            }
        }
        let text: String = bytes
            .iter()
            .filter(|byte| byte.is_ascii_graphic())
            .map(|byte| *byte as char)
            .filter(|character| character.is_ascii_alphanumeric())
            .collect();
        if text.len() < 11 {
            return Err(ElmError::Adapter(format!(
                "the adapter returned {text:?}, which is too short to be a VIN"
            )));
        }
        Ok(text)
    }

    pub fn trouble_codes(&mut self, kind: DtcKind) -> Result<Vec<TroubleCode>> {
        let lines = match self.elm.request(kind.command()) {
            Ok(lines) => lines,
            // "NO DATA" from a code request means the module has nothing to
            // report for that category, which is the normal healthy answer.
            Err(ElmError::NoData) => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let service = u8::from_str_radix(kind.command(), 16).unwrap_or(0x03);
        let mut payload = Vec::new();
        for line in &lines {
            let bytes = crate::elm::hex_bytes(line);
            if let Some(position) = bytes.iter().position(|byte| *byte == service.wrapping_add(0x40)) {
                payload.extend_from_slice(&bytes[position + 1..]);
            }
        }
        let codes = dtc::decode_all(&payload);
        Ok(codes.iter().map(|code| dtc::describe(code)).collect())
    }

    pub fn readiness(&mut self) -> Result<Readiness> {
        let lines = self.elm.request("0101")?;
        let payload = payload_after(&lines, 0x01, Some(0x01))?;
        if payload.len() < 4 {
            return Err(ElmError::Adapter("readiness reply was too short".to_string()));
        }
        let (a, b, c, d) = (payload[0], payload[1], payload[2], payload[3]);
        let _ = c;
        let mut supported = Vec::new();
        let mut incomplete = Vec::new();
        // Byte B marks a monitor as available when its bit is clear; byte D marks
        // the same monitor as complete when its bit is set. The three continuous
        // monitors use the low bits, the rest follow in the same byte.
        let monitors: [(&'static str, u8); 8] = [
            ("misfire", 0x01),
            ("fuel system", 0x02),
            ("components", 0x04),
            ("catalyst", 0x08),
            ("heated catalyst", 0x10),
            ("evaporative system", 0x20),
            ("secondary air", 0x40),
            ("oxygen sensor", 0x80),
        ];
        for (name, bit) in monitors {
            if b & bit == 0 {
                supported.push(name);
                if d & bit == 0 {
                    incomplete.push(name);
                }
            }
        }
        Ok(Readiness {
            mil_on: a & 0x80 != 0,
            stored_code_count: a & 0x7F,
            supported,
            incomplete,
        })
    }

    /// One reading for one PID, or `None` when the vehicle does not support it.
    pub fn read_pid(&mut self, definition: &PidDef) -> Result<Option<Reading>> {
        let command = format!("01{:02X}", definition.pid);
        let lines = match self.elm.request(&command) {
            Ok(lines) => lines,
            Err(ElmError::NoData) => return Ok(None),
            Err(error) => return Err(error),
        };
        let payload = match payload_after(&lines, 0x01, Some(definition.pid)) {
            Ok(payload) => payload,
            Err(ElmError::NoData) => return Ok(None),
            Err(error) => return Err(error),
        };
        if payload.len() < definition.bytes {
            return Ok(None);
        }
        let value = (definition.decode)(&payload[..definition.bytes]);
        Ok(Some(Reading {
            key: definition.key,
            label: definition.label,
            unit: definition.unit,
            value,
        }))
    }

    /// A supported-PID bitmap request, so the tool can tell "unsupported" from
    /// "the car did not answer".
    pub fn supported_pids(&mut self, base: u8) -> Result<Vec<u8>> {
        let command = format!("01{base:02X}");
        let lines = self.elm.request(&command)?;
        payload_after(&lines, 0x01, Some(base))
    }

    pub fn freeze_frame(&mut self) -> Result<Vec<Reading>> {
        let mut readings = Vec::new();
        for definition in PIDS.iter().take(10) {
            let command = format!("02{:02X}00", definition.pid);
            let lines = match self.elm.request(&command) {
                Ok(lines) => lines,
                Err(ElmError::NoData) => continue,
                Err(error) => return Err(error),
            };
            let payload = match payload_after(&lines, 0x02, Some(definition.pid)) {
                Ok(payload) => payload,
                Err(_) => continue,
            };
            // Freeze frame replies carry the frame number first.
            let data = if payload.len() > definition.bytes { &payload[1..] } else { &payload[..] };
            if data.len() < definition.bytes {
                continue;
            }
            readings.push(Reading {
                key: definition.key,
                label: definition.label,
                unit: definition.unit,
                value: (definition.decode)(&data[..definition.bytes]),
            });
        }
        Ok(readings)
    }

    /// Clear stored codes and turn off the MIL. The caller is responsible for
    /// having warned the user first.
    pub fn clear_codes(&mut self) -> Result<()> {
        let lines = self.elm.request("04")?;
        for line in &lines {
            if line.trim() == "44" || line.starts_with("44") {
                return Ok(());
            }
        }
        Err(ElmError::Adapter(format!("the module did not confirm the clear: {lines:?}")))
    }
}

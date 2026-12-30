//! The ELM327 line protocol: send a command, read until the `>` prompt, tidy up
//! the reply.
//!
//! Adapters are inconsistent. Some echo the command, some add `SEARCHING...`,
//! some split a reply across lines with `0:`, `1:` index markers, some put the
//! CAN header in front of every line. Everything here assumes the worst and
//! parses defensively, because an adapter that answers in a shape you did not
//! expect should not crash the tool.

use std::fmt;
use std::io;
use std::time::{Duration, Instant};

/// Something that can carry ELM327 command lines and reply text.
pub trait Transport {
    fn write_line(&mut self, command: &str) -> io::Result<()>;
    /// Read bytes until the `>` prompt or the timeout, and return what came back.
    fn read_reply(&mut self, timeout: Duration) -> io::Result<String>;
}

#[derive(Debug)]
pub enum ElmError {
    Io(io::Error),
    Timeout(String),
    Adapter(String),
    NoData,
    Unsupported,
}

impl fmt::Display for ElmError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ElmError::Io(error) => write!(formatter, "serial error: {error}"),
            ElmError::Timeout(command) => write!(formatter, "no reply to {command} within the timeout"),
            ElmError::Adapter(text) => write!(formatter, "adapter reported: {text}"),
            ElmError::NoData => write!(formatter, "the vehicle did not answer"),
            ElmError::Unsupported => write!(formatter, "this vehicle or adapter does not support that request"),
        }
    }
}

impl std::error::Error for ElmError {}

impl From<io::Error> for ElmError {
    fn from(error: io::Error) -> Self {
        ElmError::Io(error)
    }
}

pub type Result<T> = std::result::Result<T, ElmError>;

/// What the adapter says about itself after initialisation.
#[derive(Debug, Clone)]
pub struct AdapterInfo {
    pub identity: String,
    pub protocol: String,
    pub voltage: Option<f64>,
}

pub struct Elm<T: Transport> {
    transport: T,
    timeout: Duration,
    echo: bool,
}

impl<T: Transport> Elm<T> {
    pub fn new(transport: T) -> Self {
        Elm { transport, timeout: Duration::from_secs(6), echo: false }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    pub fn into_transport(self) -> T {
        self.transport
    }

    /// Send one command and return its reply with the noise removed.
    pub fn raw(&mut self, command: &str) -> Result<String> {
        self.transport.write_line(command)?;
        let reply = self.transport.read_reply(self.timeout)?;
        let cleaned = clean_reply(&reply, if self.echo { Some(command) } else { None });
        check_adapter_errors(&cleaned)?;
        Ok(cleaned)
    }

    /// Reset the adapter and put it in the state every other command assumes:
    /// no echo, no linefeeds, no spaces, automatic protocol detection.
    pub fn initialise(&mut self) -> Result<AdapterInfo> {
        self.transport.write_line("ATZ")?;
        // ATZ makes the adapter reboot and it answers with its identity after a
        // short pause. A slow clone can miss the first read, so read twice.
        let mut identity = String::new();
        for _ in 0..2 {
            let text = self.transport.read_reply(Duration::from_secs(3))?;
            let cleaned = clean_reply(&text, None);
            if !cleaned.trim().is_empty() {
                identity = cleaned.lines().next().unwrap_or("").trim().to_string();
                break;
            }
        }
        self.echo = false;
        for command in ["ATE0", "ATL0", "ATS0", "ATH0", "ATSP0"] {
            self.raw(command)?;
        }
        // ATSP0 only picks a protocol when the first OBD request is made, so ask
        // for one and then read back which protocol it settled on.
        let _ = self.raw("0100");
        let protocol = self.raw("ATDPN").unwrap_or_else(|_| "unknown".to_string());
        let voltage = self.battery_voltage().ok();
        if identity.is_empty() {
            identity = self.raw("ATI").unwrap_or_else(|_| "unknown adapter".to_string());
        }
        Ok(AdapterInfo { identity, protocol, voltage })
    }

    pub fn battery_voltage(&mut self) -> Result<f64> {
        let reply = self.raw("ATRV")?;
        let digits: String = reply.chars().filter(|c| c.is_ascii_digit() || *c == '.').collect();
        digits
            .parse::<f64>()
            .map_err(|_| ElmError::Adapter(format!("unreadable voltage reading: {reply}")))
    }

    /// Ask a mode 01/02/03/07/09/0A request and return the reply lines.
    pub fn request(&mut self, command: &str) -> Result<Vec<String>> {
        let reply = self.raw(command)?;
        Ok(reply.lines().map(|line| line.trim().to_string()).filter(|line| !line.is_empty()).collect())
    }
}

/// Strip the echo, the `SEARCHING...` banner, index markers and blank lines.
pub fn clean_reply(reply: &str, echo: Option<&str>) -> String {
    let echo_normalised = echo.map(|command| command.replace(' ', "").to_ascii_uppercase());
    let mut lines: Vec<String> = Vec::new();
    for line in reply.split(['\r', '\n']) {
        let mut line = line.trim().to_string();
        if line.is_empty() || line == ">" {
            continue;
        }
        if line.eq_ignore_ascii_case("SEARCHING...") || line.eq_ignore_ascii_case("SEARCHING") {
            continue;
        }
        if let Some(echo_text) = &echo_normalised {
            if line.replace(' ', "").to_ascii_uppercase() == *echo_text {
                continue;
            }
        }
        // A trailing prompt can be glued to the last line.
        if line.ends_with('>') {
            line.pop();
            line = line.trim().to_string();
            if line.is_empty() {
                continue;
            }
        }
        lines.push(line);
    }
    lines.join("\n")
}

fn check_adapter_errors(reply: &str) -> Result<()> {
    let upper = reply.to_ascii_uppercase();
    for line in upper.lines() {
        let line = line.trim();
        match line {
            "NO DATA" => return Err(ElmError::NoData),
            "?" | "UNABLE TO CONNECT" | "CAN ERROR" | "BUS INIT: ...ERROR" | "BUS ERROR" | "BUFFER FULL" | "STOPPED" => {
                return Err(ElmError::Adapter(line.to_string()))
            }
            _ => {}
        }
        if line.starts_with("UNABLE TO CONNECT") || line.starts_with("BUS INIT:") {
            return Err(ElmError::Adapter(line.to_string()));
        }
    }
    Ok(())
}

/// Every two-character hex token in a reply line, with `0:` style index markers,
/// CAN headers and any non-hex text dropped.
pub fn hex_bytes(line: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    for token in line.split(|c: char| c.is_whitespace() || c == ':') {
        if token.len() == 2 && token.chars().all(|c| c.is_ascii_hexdigit()) {
            if let Ok(value) = u8::from_str_radix(token, 16) {
                bytes.push(value);
            }
        }
    }
    bytes
}

/// All reply bytes with the positive-response service byte and its PID removed,
/// which is the useful part of a mode 01 answer.
pub fn payload_after(lines: &[String], service: u8, pid: Option<u8>) -> Result<Vec<u8>> {
    let positive = service.wrapping_add(0x40);
    let mut payload = Vec::new();
    for line in lines {
        let bytes = hex_bytes(line);
        let Some(position) = bytes.iter().position(|byte| *byte == positive) else {
            continue;
        };
        let mut rest = &bytes[position + 1..];
        if let Some(expected) = pid {
            if rest.first() == Some(&expected) {
                rest = &rest[1..];
            } else if !rest.is_empty() {
                // A CAN reply may carry a length byte before the PID.
                if rest.len() > 1 && rest[1] == expected {
                    rest = &rest[2..];
                } else {
                    continue;
                }
            }
        }
        payload.extend_from_slice(rest);
    }
    if payload.is_empty() {
        return Err(ElmError::NoData);
    }
    Ok(payload)
}

/// A transport that answers from a recorded session instead of a port.
pub struct ReplayTransport {
    exchanges: Vec<(String, String)>,
    position: usize,
}

impl ReplayTransport {
    pub fn new(exchanges: Vec<(String, String)>) -> Self {
        ReplayTransport { exchanges, position: 0 }
    }
}

impl Transport for ReplayTransport {
    fn write_line(&mut self, _command: &str) -> io::Result<()> {
        Ok(())
    }

    fn read_reply(&mut self, _timeout: Duration) -> io::Result<String> {
        if self.position >= self.exchanges.len() {
            return Ok("NO DATA\r\r>".to_string());
        }
        let (_, reply) = self.exchanges[self.position].clone();
        self.position += 1;
        Ok(reply)
    }
}

/// A transport over a real serial port, with the command echoed for recording.
pub struct SerialTransport {
    port: crate::serial::SerialPort,
    log: Vec<(String, String)>,
    last_command: String,
    clock: Instant,
}

impl SerialTransport {
    pub fn open(path: &str, baud: u32) -> io::Result<Self> {
        Ok(SerialTransport {
            port: crate::serial::open(path, baud)?,
            log: Vec::new(),
            last_command: String::new(),
            clock: Instant::now(),
        })
    }

    pub fn exchanges(&self) -> &[(String, String)] {
        &self.log
    }

    pub fn started(&self) -> Instant {
        self.clock
    }
}

impl Transport for SerialTransport {
    fn write_line(&mut self, command: &str) -> io::Result<()> {
        let mut bytes = command.as_bytes().to_vec();
        bytes.push(b'\r');
        crate::serial::write(&mut self.port, &bytes)?;
        self.last_command = command.to_string();
        Ok(())
    }

    fn read_reply(&mut self, timeout: Duration) -> io::Result<String> {
        let deadline = Instant::now() + timeout;
        let mut collected = String::new();
        let mut buffer = [0u8; 512];
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                if collected.trim().is_empty() {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "no reply before the timeout"));
                }
                break;
            }
            let slice = remaining.as_millis().min(1000) as u32;
            let count = crate::serial::read(&mut self.port, &mut buffer, slice)?;
            if count > 0 {
                collected.push_str(&String::from_utf8_lossy(&buffer[..count]));
                if collected.contains('>') {
                    break;
                }
            }
        }
        self.log.push((self.last_command.clone(), collected.clone()));
        Ok(collected)
    }
}

//! The whole stack, from a real serial file descriptor down, against an
//! emulated ELM327 on a pseudo-terminal.
//!
//! The emulator is not a mock of this crate's own types: it is a program on the
//! other side of a pty that speaks the adapter's text protocol, so the termios
//! setup, the byte timing, the prompt handling and the parsers are all exercised
//! the way they will be in a car.

use std::ffi::CStr;
use std::io::{Read, Write};
use std::os::unix::io::{FromRawFd, RawFd};
use std::time::Duration;

use obdbench::dtc::{self, Severity, System};
use obdbench::elm::{clean_reply, hex_bytes, payload_after, Elm, ElmError, ReplayTransport, SerialTransport, Transport};
use obdbench::obd::{DtcKind, Obd};

struct Pty {
    master: RawFd,
    path: String,
}

fn open_pty() -> Pty {
    unsafe {
        let master = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY);
        assert!(master >= 0, "posix_openpt failed");
        assert_eq!(libc::grantpt(master), 0, "grantpt failed");
        assert_eq!(libc::unlockpt(master), 0, "unlockpt failed");
        let mut buffer = [0i8; 256];
        assert_eq!(libc::ptsname_r(master, buffer.as_mut_ptr(), buffer.len()), 0, "ptsname_r failed");
        let path = CStr::from_ptr(buffer.as_ptr()).to_string_lossy().to_string();
        Pty { master, path }
    }
}

/// The replies a 2006 petrol car gives for the requests this tool makes.
fn reply_for(command: &str) -> String {
    match command {
        "ATZ" => "\r\rELM327 v1.5\r\r>".to_string(),
        "ATE0" | "ATL0" | "ATS0" | "ATH0" | "ATSP0" => "OK\r\r>".to_string(),
        "ATI" => "ELM327 v1.5\r\r>".to_string(),
        "ATDPN" => "A6\r\r>".to_string(),
        "ATRV" => "12.6V\r\r>".to_string(),
        "0100" => "SEARCHING...\r41 00 BE 3E B8 13\r\r>".to_string(),
        "0902" => concat!(
            "SEARCHING...\r",
            "014\r",
            "0: 49 02 01 31 48 47 42\r",
            "1: 49 02 02 48 34 31 4A\r",
            "2: 49 02 03 58 4D 4E 31\r",
            "3: 49 02 04 30 39 31 38\r",
            "4: 49 02 05 36\r",
            "\r>"
        )
        .to_string(),
        "03" => "43 01 33 03 01 00 00 00\r\r>".to_string(),
        "07" => "47 01 71 00 00 00 00 00\r\r>".to_string(),
        "0A" => "NO DATA\r\r>".to_string(),
        "0101" => "41 01 83 00 65 05\r\r>".to_string(),
        "010C" => "41 0C 1A F8\r\r>".to_string(),
        "010D" => "41 0D 32\r\r>".to_string(),
        "0105" => "41 05 5A\r\r>".to_string(),
        "0111" => "41 11 40\r\r>".to_string(),
        "0142" => "41 42 30 39\r\r>".to_string(),
        "012F" => "NO DATA\r\r>".to_string(),
        "04" => "44\r\r>".to_string(),
        _ => "?\r\r>".to_string(),
    }
}

/// Answer every command line that arrives on the master side of the pty.
fn spawn_emulator(master: RawFd) -> std::thread::JoinHandle<usize> {
    std::thread::spawn(move || {
        let mut file = unsafe { std::fs::File::from_raw_fd(master) };
        let mut pending = Vec::new();
        let mut chunk = [0u8; 256];
        let mut answered = 0usize;
        loop {
            match file.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(count) => {
                    pending.extend_from_slice(&chunk[..count]);
                    while let Some(position) = pending.iter().position(|byte| *byte == b'\r') {
                        let line: Vec<u8> = pending.drain(..=position).collect();
                        let command = String::from_utf8_lossy(&line[..line.len() - 1]).trim().to_string();
                        if command.is_empty() {
                            continue;
                        }
                        let reply = reply_for(&command);
                        if file.write_all(reply.as_bytes()).is_err() {
                            return answered;
                        }
                        file.flush().ok();
                        answered += 1;
                    }
                }
            }
        }
        answered
    })
}

#[test]
fn a_full_session_against_an_emulated_adapter() {
    let pty = open_pty();
    let emulator = spawn_emulator(pty.master);

    let transport = SerialTransport::open(&pty.path, 38400).expect("open the emulated port");
    let mut obd = Obd::new(Elm::new(transport).with_timeout(Duration::from_secs(3)));

    let info = obd.elm.initialise().expect("initialise");
    assert!(info.identity.contains("ELM327"), "identity was {:?}", info.identity);
    assert_eq!(info.protocol.trim(), "A6", "protocol was {:?}", info.protocol);
    assert!((info.voltage.unwrap_or(0.0) - 12.6).abs() < 0.01);

    let vin = obd.vehicle_vin().expect("VIN");
    assert_eq!(vin, "1HGBH41JXMN109186", "VIN was {vin}");

    let readiness = obd.readiness().expect("readiness");
    assert!(readiness.mil_on);
    assert_eq!(readiness.stored_code_count, 3);
    assert!(readiness.supported.contains(&"misfire"));
    assert!(readiness.supported.contains(&"components"));
    // The emulator reports every monitor available and only the misfire and
    // components monitors complete, which is what a car does after a battery
    // reset: the continuous monitors run first, the rest need a drive cycle.
    assert_eq!(
        readiness.incomplete,
        vec!["fuel system", "catalyst", "heated catalyst", "evaporative system", "secondary air", "oxygen sensor"]
    );

    let stored = obd.trouble_codes(DtcKind::Stored).expect("stored codes");
    assert_eq!(stored.len(), 2);
    assert_eq!(stored[0].code, "P0133");
    assert_eq!(stored[1].code, "P0301");
    assert_eq!(stored[1].severity, Severity::Stop);
    assert!(stored[1].known);

    let pending = obd.trouble_codes(DtcKind::Pending).expect("pending codes");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].code, "P0171");

    let permanent = obd.trouble_codes(DtcKind::Permanent).expect("permanent codes");
    assert!(permanent.is_empty(), "NO DATA should read as no codes, got {permanent:?}");

    let rpm = obd.read_pid(obdbench::obd::find_pid("rpm").unwrap()).expect("rpm").expect("supported");
    assert!((rpm.value - 1726.0).abs() < 0.01, "rpm was {}", rpm.value);

    let speed = obd.read_pid(obdbench::obd::find_pid("speed").unwrap()).expect("speed").expect("supported");
    assert!((speed.value - 50.0).abs() < 0.01);

    let coolant = obd.read_pid(obdbench::obd::find_pid("coolant").unwrap()).expect("coolant").expect("supported");
    assert!((coolant.value - 50.0).abs() < 0.01);

    let voltage = obd.read_pid(obdbench::obd::find_pid("voltage").unwrap()).expect("voltage").expect("supported");
    assert!((voltage.value - 12.345).abs() < 0.01, "voltage was {}", voltage.value);

    let unsupported = obd.read_pid(obdbench::obd::find_pid("fuel").unwrap()).expect("fuel");
    assert!(unsupported.is_none(), "a NO DATA reply must read as unsupported, not zero");

    obd.clear_codes().expect("clear codes");

    let exchanges = obd.elm.transport_mut().exchanges().len();
    assert!(exchanges >= 20, "only {exchanges} exchanges recorded");

    drop(obd);
    let answered = emulator.join().expect("emulator thread");
    assert!(answered >= 20, "the emulator answered {answered} commands");
}

#[test]
fn replies_are_cleaned_of_echo_banners_and_prompts() {
    let raw = "ATI\r\r\nELM327 v1.5\r\n\r\n>";
    assert_eq!(clean_reply(raw, Some("ATI")), "ELM327 v1.5");
    let searching = "SEARCHING...\r41 00 BE 3E B8 13\r\r>";
    assert_eq!(clean_reply(searching, None), "41 00 BE 3E B8 13");
    let indexed = "0: 49 02 01 31 48 47 42\r1: 49 02 02 48 34 31 4A\r>";
    assert_eq!(clean_reply(indexed, None).lines().count(), 2);
    assert_eq!(clean_reply("\r\r>", None), "");
}

#[test]
fn adapter_errors_become_typed_errors() {
    let mut transport = ScriptedTransport::new(vec!["NO DATA\r\r>", "?\r\r>", "UNABLE TO CONNECT\r\r>", "ELM327 v1.5\r\r>"]);
    let mut elm = Elm::new(&mut transport);
    assert!(matches!(elm.raw("0100"), Err(ElmError::NoData)));
    assert!(matches!(elm.raw("0100"), Err(ElmError::Adapter(_))));
    assert!(matches!(elm.raw("0100"), Err(ElmError::Adapter(_))));
    assert_eq!(elm.raw("ATI").unwrap(), "ELM327 v1.5");
}

struct ScriptedTransport<'a> {
    replies: Vec<&'a str>,
    position: usize,
}

impl<'a> ScriptedTransport<'a> {
    fn new(replies: Vec<&'a str>) -> Self {
        ScriptedTransport { replies, position: 0 }
    }
}

impl Transport for &mut ScriptedTransport<'_> {
    fn write_line(&mut self, _command: &str) -> std::io::Result<()> {
        Ok(())
    }

    fn read_reply(&mut self, _timeout: Duration) -> std::io::Result<String> {
        let reply = self.replies.get(self.position).copied().unwrap_or("NO DATA\r\r>");
        self.position += 1;
        Ok(reply.to_string())
    }
}

#[test]
fn hex_parsing_survives_headers_and_length_bytes() {
    // Header off, spaces on.
    assert_eq!(hex_bytes("41 0C 1A F8"), vec![0x41, 0x0C, 0x1A, 0xF8]);
    // Index marker from a multi-frame reply.
    assert_eq!(hex_bytes("2: 49 02 03 58 4D 4E 31"), vec![0x49, 0x02, 0x03, 0x58, 0x4D, 0x4E, 0x31]);
    // CAN header on (AT H1): the three-digit header is dropped.
    assert_eq!(hex_bytes("7E8 04 41 0C 1A F8"), vec![0x04, 0x41, 0x0C, 0x1A, 0xF8]);

    // A CAN reply carries a length byte before the service byte.
    let lines = vec!["7E8 04 41 0C 1A F8".to_string()];
    assert_eq!(payload_after(&lines, 0x01, Some(0x0C)).unwrap(), vec![0x1A, 0xF8]);

    let lines = vec!["41 0D 32".to_string()];
    assert_eq!(payload_after(&lines, 0x01, Some(0x0D)).unwrap(), vec![0x32]);
}

#[test]
fn codes_decode_and_explain() {
    assert_eq!(dtc::decode(0x01, 0x33).unwrap(), "P0133");
    assert_eq!(dtc::decode(0x03, 0x01).unwrap(), "P0301");
    assert_eq!(dtc::decode(0x41, 0x00).unwrap(), "C0100");
    assert_eq!(dtc::decode(0x81, 0x21).unwrap(), "B0121");
    assert_eq!(dtc::decode(0xC1, 0x00).unwrap(), "U0100");
    assert!(dtc::decode(0x00, 0x00).is_none());

    let misfire = dtc::describe("P0301");
    assert!(misfire.known);
    assert_eq!(misfire.severity, Severity::Stop);
    assert_eq!(misfire.system, System::Powertrain);
    assert!(misfire.meaning_ar.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c)), "Arabic text missing");

    let lean = dtc::describe("p0171");
    assert_eq!(lean.code, "P0171");
    assert!(lean.known);

    let unknown = dtc::describe("P1234");
    assert!(!unknown.known);
    assert_eq!(unknown.system, System::Powertrain);
    assert!(unknown.meaning_en.contains("fuel and air metering"));

    let network = dtc::describe("U0100");
    assert_eq!(network.system, System::Network);
    assert!(network.known);

    let decoded = dtc::decode_all(&[0x01, 0x33, 0x03, 0x01, 0x00, 0x00]);
    assert_eq!(decoded, vec!["P0133", "P0301"]);
}

#[test]
fn a_recorded_session_replays_without_a_car() {
    let exchanges = vec![
        ("ATZ".to_string(), "\r\rELM327 v1.5\r\r>".to_string()),
        ("ATE0".to_string(), "OK\r\r>".to_string()),
        ("ATL0".to_string(), "OK\r\r>".to_string()),
        ("ATS0".to_string(), "OK\r\r>".to_string()),
        ("ATH0".to_string(), "OK\r\r>".to_string()),
        ("ATSP0".to_string(), "OK\r\r>".to_string()),
        ("0100".to_string(), "SEARCHING...\r41 00 BE 3E B8 13\r\r>".to_string()),
        ("ATDPN".to_string(), "A6\r\r>".to_string()),
        ("ATRV".to_string(), "12.4V\r\r>".to_string()),
        ("0902".to_string(), "014\r0: 49 02 01 31 48 47 42\r1: 49 02 02 48 34 31 4A\r2: 49 02 03 58 4D 4E 31\r3: 49 02 04 30 39 31 38\r4: 49 02 05 36\r\r>".to_string()),
        ("03".to_string(), "43 03 01 00 00 00 00 00\r\r>".to_string()),
        ("07".to_string(), "NO DATA\r\r>".to_string()),
        ("0A".to_string(), "NO DATA\r\r>".to_string()),
    ];
    let mut obd = Obd::new(Elm::new(ReplayTransport::new(exchanges)));
    let info = obd.elm.initialise().expect("initialise a replay");
    assert!(info.identity.contains("ELM327"));
    assert_eq!(obd.vehicle_vin().unwrap(), "1HGBH41JXMN109186");
    let stored = obd.trouble_codes(DtcKind::Stored).unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].code, "P0301");
    assert!(obd.trouble_codes(DtcKind::Pending).unwrap().is_empty());
}

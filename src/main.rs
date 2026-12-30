use std::io::Write;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use obdbench::dtc;
use obdbench::elm::{AdapterInfo, Elm, ReplayTransport, Result, SerialTransport};
use obdbench::obd::{self, DtcKind, Obd, Reading};

const USAGE: &str = "\
obdbench - talk to an ELM327 adapter from the command line

USAGE:
    obdbench ports
    obdbench info    --port PORT [--baud 38400] [--json]
    obdbench codes   --port PORT [--baud 38400] [--json]
    obdbench live    --port PORT [--baud 38400] [--pids LIST] [--seconds N] [--csv FILE]
    obdbench clear   --port PORT [--baud 38400] --yes
    obdbench replay  --file SESSION.jsonl [--json]

COMMON OPTIONS:
    --record FILE   write every command and reply to FILE as JSON lines
    --lang en|ar    language for the explanations (default: en)

PID NAMES:
    load, coolant, stft1, ltft1, map, rpm, speed, timing, iat, maf, throttle,
    runtime, mil_distance, fuel, baro, voltage, ambient, fuel_type
";

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(message) => {
            eprintln!("obdbench: {message}");
            ExitCode::from(1)
        }
    }
}

struct Options {
    port: Option<String>,
    baud: u32,
    json: bool,
    pids: Vec<String>,
    seconds: u64,
    csv: Option<String>,
    record: Option<String>,
    replay: Option<String>,
    confirmed: bool,
    arabic: bool,
}

fn parse_options(arguments: &[String]) -> std::result::Result<Options, String> {
    let mut options = Options {
        port: None,
        baud: 38400,
        json: false,
        pids: Vec::new(),
        seconds: 10,
        csv: None,
        record: None,
        replay: None,
        confirmed: false,
        arabic: false,
    };
    let mut index = 0;
    while index < arguments.len() {
        let argument = &arguments[index];
        let mut value = |name: &str| -> std::result::Result<String, String> {
            index += 1;
            arguments.get(index).cloned().ok_or_else(|| format!("{name} needs a value"))
        };
        match argument.as_str() {
            "--port" => options.port = Some(value("--port")?),
            "--baud" => options.baud = value("--baud")?.parse().map_err(|_| "--baud needs a number".to_string())?,
            "--json" => options.json = true,
            "--pids" => {
                options.pids = value("--pids")?
                    .split(',')
                    .map(|item| item.trim().to_string())
                    .filter(|item| !item.is_empty())
                    .collect()
            }
            "--seconds" => options.seconds = value("--seconds")?.parse().map_err(|_| "--seconds needs a number".to_string())?,
            "--csv" => options.csv = Some(value("--csv")?),
            "--record" => options.record = Some(value("--record")?),
            "--file" => options.replay = Some(value("--file")?),
            "--yes" => options.confirmed = true,
            "--lang" => options.arabic = value("--lang")?.starts_with("ar"),
            other => return Err(format!("unknown option {other}")),
        }
        index += 1;
    }
    Ok(options)
}

fn run() -> std::result::Result<ExitCode, String> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = arguments.first().cloned() else {
        print!("{USAGE}");
        return Ok(ExitCode::SUCCESS);
    };
    if command == "--help" || command == "-h" || command == "help" {
        print!("{USAGE}");
        return Ok(ExitCode::SUCCESS);
    }
    let options = parse_options(&arguments[1..])?;

    if command == "ports" {
        list_ports();
        return Ok(ExitCode::SUCCESS);
    }

    if command == "replay" {
        let file = options.replay.clone().ok_or("replay needs --file")?;
        let exchanges = read_recording(&file).map_err(|error| format!("{file}: {error}"))?;
        let count = exchanges.len();
        let mut obd = Obd::new(Elm::new(ReplayTransport::new(exchanges)));
        let info = obd.elm.initialise().map_err(|error| error.to_string())?;
        println!("replaying {count} recorded exchanges against {}", info.identity);
        print_codes(&mut obd, options.json, options.arabic).map_err(|error| error.to_string())?;
        return Ok(ExitCode::SUCCESS);
    }

    let port = options.port.clone().ok_or("--port is required, or use `obdbench ports` to find one")?;
    let transport = SerialTransport::open(&port, options.baud)
        .map_err(|error| format!("cannot open {port}: {error}"))?;
    let mut obd = Obd::new(Elm::new(transport));
    let info = obd.elm.initialise().map_err(|error| error.to_string())?;

    let outcome = match command.as_str() {
        "info" => print_info(&info, &mut obd, options.arabic).map_err(|error| error.to_string()),
        "codes" => print_codes(&mut obd, options.json, options.arabic).map_err(|error| error.to_string()),
        "live" => stream_live(&mut obd, &options).map_err(|error| error.to_string()),
        "clear" => clear(&mut obd, &options).map_err(|error| error.to_string()),
        other => Err(format!("unknown command {other}\n\n{USAGE}")),
    };

    if let Some(path) = &options.record {
        let exchanges = obd.elm.transport_mut().exchanges();
        if let Err(error) = write_recording(path, exchanges) {
            eprintln!("obdbench: could not write the recording: {error}");
        } else if !options.json {
            println!("\nrecording written to {path} ({} exchanges)", exchanges.len());
        }
    }
    outcome?;
    Ok(ExitCode::SUCCESS)
}

fn list_ports() {
    let mut found = Vec::new();
    for directory in ["/dev", "/dev/serial/by-id"] {
        let Ok(entries) = std::fs::read_dir(directory) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let looks_serial = ["ttyUSB", "ttyACM", "ttyAMA", "rfcomm", "cu.", "tty.SLAB", "tty.wchusbserial"]
                .iter()
                .any(|prefix| name.starts_with(prefix));
            if looks_serial {
                found.push(entry.path().display().to_string());
            }
        }
    }
    found.sort();
    found.dedup();
    if found.is_empty() {
        println!("No serial adapters found under /dev.");
        println!("On Windows the port is a name such as COM3; on macOS try /dev/cu.usbserial-*.");
        return;
    }
    for path in found {
        println!("{path}");
    }
}

fn print_info(info: &AdapterInfo, obd: &mut Obd<impl obdbench::elm::Transport>, arabic: bool) -> Result<()> {
    println!("adapter    {}", info.identity);
    println!("protocol   {}", protocol_name(&info.protocol));
    if let Some(voltage) = info.voltage {
        println!("battery    {voltage:.1} V");
    }
    match obd.vehicle_vin() {
        Ok(vin) => println!("VIN        {vin}"),
        Err(error) => println!("VIN        unavailable ({error})"),
    }
    let readiness = obd.readiness()?;
    println!(
        "MIL        {}",
        if readiness.mil_on {
            if arabic { "مضاء" } else { "on" }
        } else if arabic {
            "منطفئ"
        } else {
            "off"
        }
    );
    println!("codes      {} stored", readiness.stored_code_count);
    println!("supported  {}", readiness.supported.join(", "));
    if readiness.incomplete.is_empty() {
        println!("monitors   all complete");
    } else {
        println!("monitors   not ready: {}", readiness.incomplete.join(", "));
    }
    Ok(())
}

fn protocol_name(code: &str) -> String {
    let trimmed = code.trim();
    let (number, automatic) = match trimmed.strip_prefix('A') {
        Some(rest) => (rest, true),
        None => (trimmed, false),
    };
    let name = match number {
        "0" => "none",
        "1" => "SAE J1850 PWM",
        "2" => "SAE J1850 VPW",
        "3" => "ISO 9141-2",
        "4" => "ISO 14230-4 KWP, 5 baud",
        "5" => "ISO 14230-4 KWP, fast",
        "6" => "ISO 15765-4 CAN, 11 bit, 500 kbaud",
        "7" => "ISO 15765-4 CAN, 29 bit, 500 kbaud",
        "8" => "ISO 15765-4 CAN, 11 bit, 250 kbaud",
        "9" => "ISO 15765-4 CAN, 29 bit, 250 kbaud",
        "A" => "SAE J1939 CAN",
        "B" => "USER1 CAN",
        "C" => "USER2 CAN",
        _ => return format!("{trimmed} (unrecognised protocol number)"),
    };
    if automatic {
        format!("{name} (auto)")
    } else {
        name.to_string()
    }
}

fn print_codes(obd: &mut Obd<impl obdbench::elm::Transport>, json: bool, arabic: bool) -> Result<()> {
    let mut all: Vec<(DtcKind, Vec<dtc::TroubleCode>)> = Vec::new();
    for kind in [DtcKind::Stored, DtcKind::Pending, DtcKind::Permanent] {
        match obd.trouble_codes(kind) {
            Ok(codes) => all.push((kind, codes)),
            Err(error) => {
                if !json {
                    println!("{}: {}", kind.label(), error);
                }
            }
        }
    }

    if json {
        let mut out = String::from("[");
        let mut first = true;
        for (kind, codes) in &all {
            for code in codes {
                if !first {
                    out.push(',');
                }
                first = false;
                out.push_str(&format!(
                    "{{\"code\":{},\"kind\":{},\"system\":{},\"severity\":{},\"known\":{},\"meaning_en\":{},\"meaning_ar\":{}}}",
                    quote(&code.code),
                    quote(kind.label()),
                    quote(code.system.label()),
                    quote(code.severity.label()),
                    code.known,
                    quote(&code.meaning_en),
                    quote(&code.meaning_ar)
                ));
            }
        }
        out.push(']');
        println!("{out}");
        return Ok(());
    }

    let total: usize = all.iter().map(|(_, codes)| codes.len()).sum();
    if total == 0 {
        println!("No trouble codes reported.");
        return Ok(());
    }
    for (kind, codes) in &all {
        if codes.is_empty() {
            continue;
        }
        println!("\n{} ({}):", kind.label(), codes.len());
        for code in codes {
            let (meaning, severity) = if arabic {
                (&code.meaning_ar, code.severity.label_ar())
            } else {
                (&code.meaning_en, code.severity.label())
            };
            println!("  {}  {:<22} {}", code.code, severity, meaning);
        }
    }
    Ok(())
}

fn stream_live(obd: &mut Obd<impl obdbench::elm::Transport>, options: &Options) -> Result<()> {
    let definitions: Vec<&'static obd::PidDef> = if options.pids.is_empty() {
        ["rpm", "speed", "coolant", "throttle", "load", "voltage"]
            .iter()
            .filter_map(|name| obd::find_pid(name))
            .collect()
    } else {
        let mut chosen = Vec::new();
        for name in &options.pids {
            match obd::find_pid(name) {
                Some(definition) => chosen.push(definition),
                None => eprintln!("obdbench: unknown PID {name}, skipping"),
            }
        }
        chosen
    };
    if definitions.is_empty() {
        return Err(obdbench::elm::ElmError::Adapter("no usable PIDs requested".to_string()));
    }

    let mut csv = match &options.csv {
        Some(path) => {
            let file = std::fs::File::create(path).map_err(obdbench::elm::ElmError::Io)?;
            Some(std::io::BufWriter::new(file))
        }
        None => None,
    };
    if let Some(writer) = csv.as_mut() {
        let mut header = String::from("seconds");
        for definition in &definitions {
            header.push(',');
            header.push_str(definition.key);
        }
        writeln!(writer, "{header}").map_err(obdbench::elm::ElmError::Io)?;
    }

    let started = Instant::now();
    let mut ticker = 0u64;
    while started.elapsed() < Duration::from_secs(options.seconds) {
        let mut row = String::new();
        for definition in &definitions {
            match obd.read_pid(definition) {
                Ok(Some(reading)) => {
                    if options.csv.is_none() {
                        print!("{:<24}", format_reading(definition.key, reading.value, definition.unit));
                    }
                    row.push(',');
                    row.push_str(&format!("{:.2}", reading.value));
                }
                Ok(None) => {
                    if options.csv.is_none() {
                        print!("{:<22}", format!("{} unsupported", definition.key));
                    }
                    row.push(',');
                }
                Err(error) => {
                    if options.csv.is_none() {
                        print!("{:<22}", format!("{} error", definition.key));
                    }
                    row.push(',');
                    eprintln!("\nobdbench: {}: {error}", definition.key);
                }
            }
        }
        if options.csv.is_none() {
            println!();
            std::io::stdout().flush().ok();
        }
        if let Some(writer) = csv.as_mut() {
            writeln!(writer, "{:.2}{row}", started.elapsed().as_secs_f64()).map_err(obdbench::elm::ElmError::Io)?;
        }
        ticker += 1;
        std::thread::sleep(Duration::from_millis(200));
    }
    if let Some(mut writer) = csv {
        writer.flush().map_err(obdbench::elm::ElmError::Io)?;
        if let Some(path) = &options.csv {
            println!("{ticker} samples written to {path}");
        }
    }
    Ok(())
}

fn clear(obd: &mut Obd<impl obdbench::elm::Transport>, options: &Options) -> Result<()> {
    if !options.confirmed {
        eprintln!("Clearing codes erases the freeze frame and resets the readiness monitors.");
        eprintln!("It also hides a problem instead of fixing it: the light goes out, the cause stays.");
        println!("Nothing was cleared. Re-run with --yes if you mean it.");
        return Ok(());
    }
    obd.clear_codes()?;
    println!("The module confirmed the clear. Stored codes and the freeze frame are gone.");
    println!("Readiness monitors will need a drive cycle before they report again.");
    Ok(())
}

/// Whole numbers for the units that are read in whole numbers, one decimal for
/// the ones where a tenth matters.
fn format_reading(key: &str, value: f64, unit: &str) -> String {
    let one_decimal = matches!(unit, "V" | "%" | "g/s");
    if one_decimal {
        format!("{key} {value:.1}{}", if unit == "code" { "" } else { "" })
    } else {
        format!("{key} {value:.0}")
    }
}

fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other if (other as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", other as u32)),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn write_recording(path: &str, exchanges: &[(String, String)]) -> std::io::Result<()> {
    let mut file = std::fs::File::create(path)?;
    for (command, reply) in exchanges {
        writeln!(file, "{{\"command\":{},\"reply\":{}}}", quote(command), quote(reply))?;
    }
    Ok(())
}

/// A recording is one JSON object per line with `command` and `reply` strings.
fn read_recording(path: &str) -> std::io::Result<Vec<(String, String)>> {
    let text = std::fs::read_to_string(path)?;
    let mut exchanges = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let command = field(line, "command").unwrap_or_default();
        let reply = field(line, "reply").unwrap_or_default();
        exchanges.push((command, reply));
    }
    Ok(exchanges)
}

fn field(line: &str, name: &str) -> Option<String> {
    let key = format!("\"{name}\":\"");
    let start = line.find(&key)? + key.len();
    let rest = &line[start..];
    let mut value = String::new();
    let mut characters = rest.chars();
    while let Some(character) = characters.next() {
        match character {
            '\\' => match characters.next()? {
                'n' => value.push('\n'),
                'r' => value.push('\r'),
                't' => value.push('\t'),
                '"' => value.push('"'),
                '\\' => value.push('\\'),
                'u' => {
                    let hex: String = (0..4).filter_map(|_| characters.next()).collect();
                    if let Ok(code) = u32::from_str_radix(&hex, 16) {
                        if let Some(character) = char::from_u32(code) {
                            value.push(character);
                        }
                    }
                }
                other => value.push(other),
            },
            '"' => return Some(value),
            other => value.push(other),
        }
    }
    Some(value)
}

#[allow(dead_code)]
fn unused(_: Reading) {}

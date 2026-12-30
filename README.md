# obdbench

A command-line bench for an ELM327 OBD-II adapter. It reads the VIN, stored, pending and permanent trouble codes, the readiness monitors and live data from a car, explains each code in plain English or Arabic, and records the session so you can read it back later without the car.

It talks to the adapter directly over a serial port. No server, no account, nothing uploaded, no Python or vendor driver in between.

## What it does

| Command | What you get |
| --- | --- |
| `obdbench ports` | The serial devices on this machine, so you know which `--port` to pass |
| `obdbench info` | Adapter identity, the protocol the car settled on, battery voltage, VIN, MIL state, stored code count, which emissions monitors the car supports and which are not ready |
| `obdbench codes` | Stored, pending and permanent codes, each with a system, a severity and a one-line meaning, in English or Arabic, as text or as JSON |
| `obdbench live` | Live PID values printed once per sample, or written to a CSV file |
| `obdbench clear` | Clears stored codes and the MIL, behind a confirmation flag that explains what it hides |
| `obdbench replay` | Re-runs a recorded session from a file, with no adapter attached |

Every run can write a recording with `--record FILE`: one JSON object per command and reply. `replay` reads it back, which is how a fault gets discussed with someone who was not in the car.

## A real run

This is the actual output of the binary in this repository, talking to the emulator in `scripts/emulate.py` over a pseudo-terminal. It is not edited.

```
$ obdbench info
adapter    ELM327 v1.5
protocol   ISO 15765-4 CAN, 11 bit, 500 kbaud (auto)
battery    12.6 V
VIN        1HGBH41JXMN109186
MIL        on
codes      3 stored
supported  misfire, fuel system, components, catalyst, heated catalyst, evaporative system, secondary air, oxygen sensor
monitors   not ready: fuel system, catalyst, heated catalyst, evaporative system, secondary air, oxygen sensor

$ obdbench codes

stored (2):
  P0133  monitor                Manufacturer-specific or unlisted code in fuel and air metering, or an auxiliary emission control
  P0301  stop driving           Cylinder 1 misfire detected

pending (1):
  P0171  fix soon               Fuel system too lean, bank 1

$ obdbench live --pids rpm,speed,coolant,voltage --seconds 2
rpm 1726                speed 50                coolant 50              voltage 12.3            
rpm 1726                speed 50                coolant 50              voltage 12.3            
rpm 1726                speed 50                coolant 50              voltage 12.3            
rpm 1726                speed 50                coolant 50              voltage 12.3            
rpm 1726                speed 50                coolant 50              voltage 12.3            
rpm 1726                speed 50                coolant 50              voltage 12.3            
rpm 1726                speed 50                coolant 50              voltage 12.3            
rpm 1726                speed 50                coolant 50              voltage 12.3            
rpm 1726                speed 50                coolant 50              voltage 12.3            
rpm 1726                speed 50                coolant 50              voltage 12.3            

$ obdbench codes --lang ar

stored (2):
  P0133  تحت المراقبة           كود خاص بالشركة المصنعة أو غير مدرج في منظومة الوقود والهواء أو أحد ملحقات التحكم في العادم
  P0301  أوقف القيادة           احتراق غير منتظم في الأسطوانة 1

pending (1):
  P0171  يجب الإصلاح قريبًا     خليط الوقود فقير جدًا في البنك الأول

$ obdbench clear
Clearing codes erases the freeze frame and resets the readiness monitors.
It also hides a problem instead of fixing it: the light goes out, the cause stays.
Nothing was cleared. Re-run with --yes if you mean it.

$ obdbench codes --record /tmp/session.jsonl
recording has 12 command/reply pairs

$ obdbench replay --file /tmp/session.jsonl
replaying 12 recorded exchanges against ELM327 v1.5

stored (2):
  P0133  monitor                Manufacturer-specific or unlisted code in fuel and air metering, or an auxiliary emission control
  P0301  stop driving           Cylinder 1 misfire detected

pending (1):
  P0171  fix soon               Fuel system too lean, bank 1
```

## Install

Prebuilt Linux x86-64 binary: take `obdbench-linux-x86_64` from the latest release, make it executable, run it.

```
chmod +x obdbench-linux-x86_64
./obdbench-linux-x86_64 ports
```

From source, anywhere with a Rust toolchain:

```
cargo build --release
./target/release/obdbench ports
```

On Windows the port is a name such as `COM3`. On macOS it looks like `/dev/cu.usbserial-1420`. The crate has no build dependencies: libc on Unix, `windows-sys` on Windows, both fetched by cargo.

An ELM327 adapter is a serial device. Bluetooth adapters show up as a serial port once the operating system has paired them (`/dev/rfcomm0` on Linux, a `COM` port on Windows, `/dev/cu.*` on macOS); obdbench talks to that port and does not do Bluetooth pairing itself. USB adapters with a CH340 or FTDI chip appear as `/dev/ttyUSB0` or a `COM` port.

## Usage

```
obdbench info  --port /dev/ttyUSB0
obdbench codes --port /dev/ttyUSB0 --json
obdbench codes --port /dev/ttyUSB0 --lang ar
obdbench live  --port /dev/ttyUSB0 --pids rpm,speed,coolant --seconds 30 --csv drive.csv
obdbench codes --port /dev/ttyUSB0 --record session.jsonl
obdbench replay --file session.jsonl
```

Default baud rate is 38400, which is what an ELM327 expects. `--baud` changes it for the clones that ship set to something else.

### Live PIDs

`load, coolant, stft1, ltft1, map, rpm, speed, timing, iat, maf, throttle, runtime, mil_distance, fuel, baro, voltage, ambient, fuel_type`

A PID the car does not support is reported as unsupported, not as zero. A PID the car does not answer is reported as unsupported too, which is the honest reading of `NO DATA`.

## What is verified, and what is not

Verified here, on Linux:

- 6 tests, including a full session against an emulated adapter on a real pseudo-terminal: termios setup, prompt handling, VIN assembly from a multi-frame reply, code decoding, readiness bits, live PID formulas, clear confirmation, recording and replay.
- The release binary was built and run on this machine; the transcript above is its output.
- The Windows serial backend type-checks against the Windows target (`cargo check --target x86_64-pc-windows-gnu`). It has not been run on Windows hardware, because there is no Windows machine here.

Not verified:

- A real car and a real adapter. Everything above runs against an emulator that answers the way a 2006 petrol car answers. The protocol work is real, the wiring is not.
- Bluetooth pairing and the RFCOMM layer: that is the operating system's job, and it was not exercised.
- Diesel-specific monitors and manufacturer-specific codes beyond the ones in the table.

The tool does not program, flash or tune an engine control unit. It reads, and it clears codes when you tell it to twice.

## How it is built

```
src/serial.rs   raw serial port: termios on Unix, Win32 communication API on Windows
src/elm.rs      the ELM327 text protocol over any Transport, plus recording and replay
src/obd.rs      OBD-II services: VIN, codes, freeze frame, readiness, live PIDs, clear
src/dtc.rs      code decoding and the built-in explanation table (English and Arabic)
src/main.rs     the command line
tests/          the emulator, on a pseudo-terminal, plus parser and decoder tests
scripts/        the same emulator as a standalone script, and the demo that produced the transcript
```

The protocol layer is generic over a `Transport` trait, so the same code runs over a serial port, over a recording, or over a test double. That is why the tests do not need a car.

## Trying it without an adapter

```
python3 scripts/emulate.py &
# it prints a path such as /dev/pts/7
./target/release/obdbench info --port /dev/pts/7
```

`scripts/demo.sh` runs the whole transcript above.

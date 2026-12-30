//! A serial port, opened for raw bytes, with no C dependency.
//!
//! ELM327 adapters are plain serial devices: 38400 baud, 8N1, no flow control,
//! bytes until a `>` prompt. The Unix side uses termios through libc; the
//! Windows side uses the Win32 communication API. Neither needs a system
//! library at build time, which is why this works on a machine with no
//! development headers installed.

use std::io;

/// A serial port with a read timeout, in the units the ELM327 expects.
pub struct SerialPort {
    path: String,
    baud: u32,
    #[cfg(unix)]
    file: std::fs::File,
    #[cfg(windows)]
    handle: std::os::windows::io::OwnedHandle,
}

impl SerialPort {
    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn baud(&self) -> u32 {
        self.baud
    }
}

#[cfg(unix)]
mod platform {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::io::AsRawFd;

    fn speed_constant(baud: u32) -> io::Result<libc::speed_t> {
        Ok(match baud {
            9600 => libc::B9600,
            19200 => libc::B19200,
            38400 => libc::B38400,
            57600 => libc::B57600,
            115200 => libc::B115200,
            230400 => libc::B230400,
            other => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("unsupported baud rate {other}; use 9600, 19200, 38400, 57600, 115200 or 230400"),
                ))
            }
        })
    }

    pub fn open(path: &str, baud: u32) -> io::Result<SerialPort> {
        let speed = speed_constant(baud)?;
        let file = std::fs::OpenOptions::new().read(true).write(true).open(path)?;
        let fd = file.as_raw_fd();
        unsafe {
            let mut settings: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(fd, &mut settings) != 0 {
                return Err(io::Error::last_os_error());
            }
            libc::cfmakeraw(&mut settings);
            settings.c_cflag |= libc::CLOCAL | libc::CREAD;
            settings.c_cflag &= !libc::CRTSCTS;
            settings.c_cc[libc::VMIN] = 0;
            settings.c_cc[libc::VTIME] = 0;
            if libc::cfsetispeed(&mut settings, speed) != 0 || libc::cfsetospeed(&mut settings, speed) != 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::tcsetattr(fd, libc::TCSANOW, &settings) != 0 {
                return Err(io::Error::last_os_error());
            }
            libc::tcflush(fd, libc::TCIOFLUSH);
        }
        Ok(SerialPort { path: path.to_string(), baud, file })
    }

    pub fn write(port: &mut SerialPort, bytes: &[u8]) -> io::Result<()> {
        port.file.write_all(bytes)?;
        port.file.flush()
    }

    pub fn read(port: &mut SerialPort, buffer: &mut [u8], timeout_ms: u32) -> io::Result<usize> {
        let fd = port.file.as_raw_fd();
        let mut read_set: libc::fd_set = unsafe { std::mem::zeroed() };
        unsafe { libc::FD_ZERO(&mut read_set) };
        unsafe { libc::FD_SET(fd, &mut read_set) };
        let mut timeout = libc::timeval {
            tv_sec: (timeout_ms / 1000) as libc::time_t,
            tv_usec: ((timeout_ms % 1000) * 1000) as libc::suseconds_t,
        };
        let ready = unsafe { libc::select(fd + 1, &mut read_set, std::ptr::null_mut(), std::ptr::null_mut(), &mut timeout) };
        if ready < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                return Ok(0);
            }
            return Err(error);
        }
        if ready == 0 {
            return Ok(0);
        }
        let mut chunk = [0u8; 512];
        let limit = buffer.len().min(chunk.len());
        let count = port.file.read(&mut chunk[..limit])?;
        buffer[..count].copy_from_slice(&chunk[..count]);
        Ok(count)
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Devices::Communication::{GetCommState, SetCommState, SetCommTimeouts, COMMTIMEOUTS, DCB};
    use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, OPEN_EXISTING,
    };

    fn wide(path: &str) -> Vec<u16> {
        let name = if path.starts_with("\\\\") { path.to_string() } else { format!("\\\\.\\{path}") };
        name.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn open(path: &str, baud: u32) -> io::Result<SerialPort> {
        let name = wide(path);
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let handle: OwnedHandle = unsafe { OwnedHandle::from_raw_handle(handle as _) };
        unsafe {
            let mut state: DCB = std::mem::zeroed();
            state.DCBlength = std::mem::size_of::<DCB>() as u32;
            if GetCommState(handle.as_raw_handle() as HANDLE, &mut state) == 0 {
                return Err(io::Error::last_os_error());
            }
            state.BaudRate = baud;
            state.ByteSize = 8;
            state.Parity = 0; // NOPARITY
            state.StopBits = 0; // ONESTOPBIT
            // windows-sys exposes the DCB flag word as one u32, so the flags are
            // set by bit position rather than by name. Only three matter for an
            // ELM327: binary mode, DTR enabled, RTS enabled, no flow control.
            state._bitfield = 0;
            state._bitfield |= 1 << 0; // fBinary
            state._bitfield |= 1 << 4; // fDtrControl = DTR_CONTROL_ENABLE
            state._bitfield |= 1 << 12; // fRtsControl = RTS_CONTROL_ENABLE
            if SetCommState(handle.as_raw_handle() as HANDLE, &state) == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut timeouts: COMMTIMEOUTS = std::mem::zeroed();
            timeouts.ReadIntervalTimeout = 20;
            timeouts.ReadTotalTimeoutMultiplier = 0;
            timeouts.ReadTotalTimeoutConstant = 200;
            timeouts.WriteTotalTimeoutMultiplier = 0;
            timeouts.WriteTotalTimeoutConstant = 500;
            if SetCommTimeouts(handle.as_raw_handle() as HANDLE, &timeouts) == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(SerialPort { path: path.to_string(), baud, handle })
    }

    pub fn write(port: &mut SerialPort, bytes: &[u8]) -> io::Result<()> {
        let mut written = 0u32;
        let ok = unsafe {
            WriteFile(port.handle.as_raw_handle() as HANDLE, bytes.as_ptr(), bytes.len() as u32, &mut written, std::ptr::null_mut())
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        unsafe { FlushFileBuffers(port.handle.as_raw_handle() as HANDLE) };
        Ok(())
    }

    pub fn read(port: &mut SerialPort, buffer: &mut [u8], _timeout_ms: u32) -> io::Result<usize> {
        let mut read = 0u32;
        let ok = unsafe {
            ReadFile(port.handle.as_raw_handle() as HANDLE, buffer.as_mut_ptr(), buffer.len() as u32, &mut read, std::ptr::null_mut())
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(read as usize)
    }
}

pub use platform::{open, read, write};

impl std::fmt::Debug for SerialPort {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "SerialPort({} at {} baud)", self.path, self.baud)
    }
}

#[cfg(not(any(unix, windows)))]
compile_error!("obdbench needs a Unix or Windows serial backend");

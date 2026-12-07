//! Opt-in title-frame arrival timestamps, independent of the overlay and FG.
//! No per-frame I/O or clock query is added when LARP_FRAME_CAPTURE is unset.

use std::fs::File;
use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

const MAGIC: &[u8; 8] = b"LARPFT01";
static CAPTURE: OnceLock<Option<Mutex<Option<File>>>> = OnceLock::new();
static STREAMS: AtomicU64 = AtomicU64::new(0);

fn frequency() -> io::Result<u64> {
    let mut value = 0i64;
    // SAFETY: the pointer refers to a writable i64.
    if unsafe { QueryPerformanceFrequency(&mut value) } == 0 || value <= 0 {
        return Err(io::Error::other("QueryPerformanceFrequency failed"));
    }
    Ok(value as u64)
}

fn write_header(out: &mut impl Write, frequency: u64) -> io::Result<()> {
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(MAGIC);
    bytes[8..].copy_from_slice(&frequency.to_le_bytes());
    out.write_all(&bytes)
}

fn write_sample(out: &mut impl Write, stream: u64, tick: i64) -> io::Result<()> {
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&stream.to_le_bytes());
    bytes[8..].copy_from_slice(&tick.to_le_bytes());
    out.write_all(&bytes)
}

fn capture() -> Option<&'static Mutex<Option<File>>> {
    CAPTURE
        .get_or_init(|| {
            let path = std::env::var_os("LARP_FRAME_CAPTURE").filter(|p| !p.is_empty())?;
            let result = (|| {
                let frequency = frequency()?;
                let mut file = File::create_new(&path)?;
                write_header(&mut file, frequency)?;
                Ok::<_, io::Error>(file)
            })();
            match result {
                Ok(file) => {
                    tracing::info!(?path, "recording title-frame QPC timestamps");
                    Some(Mutex::new(Some(file)))
                }
                Err(error) => {
                    tracing::warn!(?path, %error, "title-frame capture could not start");
                    None
                }
            }
        })
        .as_ref()
}

/// Each Meter has its own stream; never join intervals across recreated presenters.
pub(crate) struct Stream {
    file: &'static Mutex<Option<File>>,
    id: u64,
}

impl Stream {
    pub(crate) fn new() -> Option<Self> {
        Some(Self {
            file: capture()?,
            id: STREAMS.fetch_add(1, Ordering::Relaxed),
        })
    }

    pub(crate) fn frame(&self) {
        let mut tick = 0i64;
        // SAFETY: the pointer refers to a writable i64.
        let ok = unsafe { QueryPerformanceCounter(&mut tick) } != 0;
        let mut held = self.file.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(file) = held.as_mut() {
            let result = if ok {
                // One small, OS-buffered write, not a disk flush. Do not keep
                // user-space buffered samples that are lost on process exit.
                write_sample(file, self.id, tick)
            } else {
                Err(io::Error::other("QueryPerformanceCounter failed"))
            };
            if let Err(error) = result {
                tracing::warn!(%error, "title-frame capture stopped; output may be incomplete");
                *held = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_format_is_fixed_width_little_endian() {
        let mut bytes = Vec::new();
        write_header(&mut bytes, 10_000_000).unwrap();
        write_sample(&mut bytes, 3, 123_456).unwrap();
        write_sample(&mut bytes, 7, 123_789).unwrap();
        assert_eq!(&bytes[..8], b"LARPFT01");
        assert_eq!(bytes.len(), 48);
        assert_eq!(
            u64::from_le_bytes(bytes[8..16].try_into().unwrap()),
            10_000_000
        );
        assert_eq!(u64::from_le_bytes(bytes[16..24].try_into().unwrap()), 3);
        assert_eq!(
            i64::from_le_bytes(bytes[24..32].try_into().unwrap()),
            123_456
        );
        assert_eq!(u64::from_le_bytes(bytes[32..40].try_into().unwrap()), 7);
        assert_eq!(
            i64::from_le_bytes(bytes[40..48].try_into().unwrap()),
            123_789
        );
    }

    #[test]
    fn windows_performance_counter_frequency_is_positive() {
        assert!(frequency().unwrap() > 0);
    }
}

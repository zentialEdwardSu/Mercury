use crate::{err, Result};
use flate2::{write::ZlibEncoder, Compression};
use std::{
    borrow::Cow,
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub struct Image<'a> {
    pub width: usize,
    pub height: usize,
    pub components: usize,
    pub jpeg: bool,
    pub bytes: Cow<'a, [u8]>,
}
fn dimensions(width: usize, height: usize) -> Result<()> {
    // Reject malformed dimensions before attempting an allocation.
    if width == 0
        || height == 0
        || width > 16384
        || height > 16384
        || width.checked_mul(height).is_none_or(|n| n > 32_000_000)
    {
        return Err(err("KFX_IMAGE_DIMENSIONS"));
    }
    Ok(())
}
fn jpeg(data: &[u8]) -> Result<Image<'_>> {
    let mut pos = 2usize;
    while pos < data.len() {
        if data[pos] != 0xff {
            return Err(err("JPEG_MARKER"));
        }
        while data.get(pos) == Some(&0xff) {
            pos += 1
        }
        let marker = *data.get(pos).ok_or_else(|| err("JPEG_MARKER"))?;
        pos += 1;
        if marker == 0xd9 || marker == 0xda {
            break;
        }
        if marker == 1 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        let size = u16::from_be_bytes(
            data.get(pos..pos + 2)
                .ok_or_else(|| err("JPEG_SEGMENT"))?
                .try_into()
                .unwrap(),
        ) as usize;
        if size < 2 || pos + size > data.len() {
            return Err(err("JPEG_SEGMENT"));
        }
        if [0xc0, 0xc1, 0xc2].contains(&marker) {
            let frame = &data[pos + 2..pos + size];
            if frame.len() < 6 || frame[0] != 8 {
                return Err(err("JPEG_COLOR"));
            }
            let height = u16::from_be_bytes(frame[1..3].try_into().unwrap()) as usize;
            let width = u16::from_be_bytes(frame[3..5].try_into().unwrap()) as usize;
            let components = frame[5] as usize;
            dimensions(width, height)?;
            if ![1, 3].contains(&components) {
                return Err(err("JPEG_COLOR"));
            }
            if !data.ends_with(&[0xff, 0xd9]) {
                return Err(err("JPEG_TRUNCATED"));
            }
            return Ok(Image {
                width,
                height,
                components,
                jpeg: true,
                bytes: Cow::Borrowed(data),
            });
        }
        pos += size;
    }
    Err(err("JPEG_FRAME"))
}
fn bmp(path: &Path) -> Result<Image<'static>> {
    let mut file = fs::File::open(path)?;
    let mut data = [0u8; 54];
    file.read_exact(&mut data)?;
    if !data.starts_with(b"BM") {
        return Err(err("JXR_BMP_FORMAT"));
    }
    let u16_at = |i| u16::from_le_bytes(data[i..i + 2].try_into().unwrap());
    let u32_at = |i| u32::from_le_bytes(data[i..i + 4].try_into().unwrap());
    let start = u32_at(10) as usize;
    let width = i32::from_le_bytes(data[18..22].try_into().unwrap());
    let h = i32::from_le_bytes(data[22..26].try_into().unwrap());
    if width <= 0
        || h == 0
        || h == i32::MIN
        || u32_at(14) < 40
        || u16_at(26) != 1
        || u16_at(28) != 24
        || u32_at(30) != 0
    {
        return Err(err("JXR_BMP_FORMAT"));
    }
    let width = width as usize;
    let height = h.unsigned_abs() as usize;
    dimensions(width, height)?;
    let row = (width * 3 + 3) & !3;
    let end = start
        .checked_add(
            row.checked_mul(height)
                .ok_or_else(|| err("JXR_BMP_RANGE"))?,
        )
        .ok_or_else(|| err("JXR_BMP_RANGE"))?;
    if start < 54 || end as u64 > file.metadata()?.len() {
        return Err(err("JXR_BMP_RANGE"));
    }
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    let mut buffer = vec![0u8; width * 3];
    for output_y in 0..height {
        let input_y = if h > 0 {
            height - output_y - 1
        } else {
            output_y
        };
        file.seek(SeekFrom::Start((start + input_y * row) as u64))?;
        file.read_exact(&mut buffer)?;
        for pixel in buffer.as_chunks_mut::<3>().0 {
            pixel.swap(0, 2);
        }
        encoder.write_all(&buffer)?;
    }
    Ok(Image {
        width,
        height,
        components: 3,
        jpeg: false,
        bytes: Cow::Owned(encoder.finish()?),
    })
}
pub struct Decoder {
    directory: PathBuf,
    executable: Option<PathBuf>,
}
impl Decoder {
    pub fn new(output: &Path) -> Self {
        let mut directory = output.as_os_str().to_owned();
        directory.push(".images");
        Self {
            directory: PathBuf::from(directory),
            executable: None,
        }
    }
    fn executable(&mut self) -> Result<PathBuf> {
        if let Some(path) = &self.executable {
            return Ok(path.clone());
        }
        #[cfg(any(test, debug_assertions))]
        if let Some(path) = std::env::var_os("MERCURY_JXR_DECODER") {
            let path = PathBuf::from(path);
            self.executable = Some(path.clone());
            return Ok(path);
        }
        let path = {
            let mut local = std::env::current_exe()?;
            local.set_file_name(if cfg!(windows) {
                "mercury-jxr.exe"
            } else {
                "mercury-jxr"
            });
            if local.is_file() {
                local
            } else if cfg!(windows) {
                PathBuf::from("JxrDecApp.exe")
            } else {
                return Err(err("KFX_JXR_DECODER_MISSING"));
            }
        };
        self.executable = Some(path.clone());
        Ok(path)
    }
    pub fn decode<'a>(&mut self, raw: &'a [u8]) -> Result<Image<'a>> {
        if raw.starts_with(&[0xff, 0xd8]) {
            return jpeg(raw);
        }
        if !raw.starts_with(b"II\xbc\x01") {
            return Err(err("KFX_IMAGE_FORMAT_UNSUPPORTED"));
        }
        if raw.len() > 32 * 1024 * 1024 {
            return Err(err("KFX_JXR_INPUT_LIMIT"));
        }
        let executable = self.executable()?;
        fs::create_dir(&self.directory)?;
        let input = self.directory.join("source.jxr");
        let output = self.directory.join("decoded.bmp");
        let result = (|| -> Result<Image> {
            fs::write(&input, raw)?;
            let mut child = Command::new(executable)
                .arg("-i")
                .arg(&input)
                .arg("-o")
                .arg(&output)
                .args(["-c", "0"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|_| err("KFX_JXR_DECODER_MISSING"))?;
            let start = Instant::now();
            let status = loop {
                match child.try_wait() {
                    Ok(Some(status)) => break status,
                    Ok(None) => {}
                    Err(_) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(err("KFX_JXR_DECODE_FAILED"));
                    }
                }
                if start.elapsed() > Duration::from_secs(60) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(err("KFX_JXR_TIMEOUT"));
                }
                if fs::metadata(&output).is_ok_and(|m| m.len() > 100 * 1024 * 1024) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(err("KFX_JXR_OUTPUT_LIMIT"));
                }
                thread::sleep(Duration::from_millis(25));
            };
            if !status.success() {
                return Err(err("KFX_JXR_DECODE_FAILED"));
            }
            if fs::metadata(&output)?.len() > 100 * 1024 * 1024 {
                return Err(err("KFX_JXR_OUTPUT_LIMIT"));
            }
            bmp(&output)
        })();
        let _ = fs::remove_file(&input);
        let _ = fs::remove_file(&output);
        let cleanup = fs::remove_dir(&self.directory);
        let image = result?;
        cleanup?;
        Ok(image)
    }
}

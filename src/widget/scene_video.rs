//! Video recording of a [`SceneWindow`](crate::SceneWindow) (silx
//! `plot3d.actions.io.VideoAction`): a 360° rotation about the vertical axis,
//! written as a numbered PNG series or as one MNG-VLC file
//! (`plot3d/utils/mng.py`).

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use crate::render::save::{SaveError, encode_png, rgba_to_rgb};
use crate::widget::scene_window::force_extension;

/// Frames of a recording: silx `int(4.0 * 25)` (4 seconds at 25 fps).
pub const VIDEO_FRAMES: usize = 100;
/// Frame rate written in the MNG header (silx `mng.convert(fps=25)`).
const MNG_FPS: u32 = 25;

/// Output of the "Record video" dialog's two filters (silx `VideoAction.PNG_SERIE_FILTER`
/// / `MNG_FILTER`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoFormat {
    /// "Serie of PNG files (*.png)": one file per frame, a counter before the extension.
    PngSeries,
    /// "Multiple-image Network Graphics file (*.mng)".
    Mng,
}

impl VideoFormat {
    /// The filter's extension, without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            Self::PngSeries => "png",
            Self::Mng => "mng",
        }
    }

    /// `path` with the filter's extension forced, as silx `VideoAction._triggered`.
    pub fn apply_extension(self, path: &Path) -> PathBuf {
        force_extension(path, self.extension())
    }
}

/// The file of frame `index` of a PNG series: silx `_saveAsPNGSerie` inserts the
/// zero-padded counter (`int(log10(nb_frames)) + 1` digits) before the last `.`.
pub fn png_series_path(path: &Path, index: usize, nb_frames: usize) -> PathBuf {
    let digits = nb_frames.max(1).ilog10() as usize + 1;
    let name = path.to_string_lossy();
    let (stem, ext) = match name.rfind('.') {
        Some(dot) => name.split_at(dot),
        None => (&*name, ""),
    };
    PathBuf::from(format!("{stem}{index:0digits$}{ext}"))
}

/// Writes the frames of one recording as they are grabbed.
pub struct VideoRecorder {
    path: PathBuf,
    format: VideoFormat,
    nb_frames: usize,
    size: (u32, u32),
    written: usize,
    mng: Option<BufWriter<File>>,
}

impl VideoRecorder {
    /// Start a recording of `nb_frames` frames of `size` pixels into `path`
    /// (already carrying the format's extension).
    pub fn new(
        path: &Path,
        format: VideoFormat,
        size: (u32, u32),
        nb_frames: usize,
    ) -> Result<Self, SaveError> {
        let mng = match format {
            VideoFormat::PngSeries => None,
            VideoFormat::Mng => {
                let mut file = BufWriter::new(File::create(path)?);
                file.write_all(&mng_header(size, nb_frames))?;
                Some(file)
            }
        };
        Ok(Self {
            path: path.to_path_buf(),
            format,
            nb_frames,
            size,
            written: 0,
            mng,
        })
    }

    /// Pixel size of the frames.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Frames written so far.
    pub fn written(&self) -> usize {
        self.written
    }

    /// Frames the recording is made of.
    pub fn nb_frames(&self) -> usize {
        self.nb_frames
    }

    /// Append one `size` RGBA frame.
    pub fn push(&mut self, rgba: &[u8]) -> Result<(), SaveError> {
        let (w, h) = self.size;
        match (&mut self.mng, self.format) {
            (Some(file), _) => {
                let png = png_rgb(&rgba_to_rgb(rgba, w, h), w, h)?;
                file.write_all(&mng_image_chunks(&png))?;
            }
            (None, _) => {
                let file = png_series_path(&self.path, self.written, self.nb_frames);
                std::fs::write(file, encode_png(rgba, w, h)?)?;
            }
        }
        self.written += 1;
        Ok(())
    }

    /// Complete the recording (the MNG footer).
    pub fn finish(mut self) -> Result<(), SaveError> {
        if let Some(mut file) = self.mng.take() {
            file.write_all(&png_chunk(b"MEND", b""))?;
            file.flush()?;
        }
        Ok(())
    }

    /// Abandon the recording: a PNG series keeps the frames already written, an
    /// MNG file is deleted (silx `_saveAsPNGSerie` / `_saveAsMNG` on `GeneratorExit`).
    pub fn abort(mut self) {
        if self.mng.take().is_some() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

/// A PNG/MNG chunk: length, type, data, CRC of type + data (silx `_png_chunk`).
fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut chunk = Vec::with_capacity(data.len() + 12);
    chunk.extend_from_slice(&(data.len() as u32).to_be_bytes());
    chunk.extend_from_slice(kind);
    chunk.extend_from_slice(data);
    chunk.extend_from_slice(&crc32(&chunk[4..]).to_be_bytes());
    chunk
}

/// MNG signature and MHDR (silx `mng.convert`, first image).
fn mng_header((width, height): (u32, u32), nb_images: usize) -> Vec<u8> {
    let n = nb_images as u32;
    let mut data = Vec::with_capacity(28);
    for v in [width, height, MNG_FPS, n + 1, n, n, 1] {
        data.extend_from_slice(&v.to_be_bytes());
    }
    let mut out = b"\x8aMNG\r\n\x1a\n".to_vec();
    out.extend(png_chunk(b"MHDR", &data));
    out
}

fn png_rgb(rgb: &[u8], width: u32, height: u32) -> Result<Vec<u8>, png::EncodingError> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header()?.write_image_data(rgb)?;
    }
    Ok(out)
}

/// The IHDR, IDAT and IEND chunks of an encoded PNG, verbatim: the MNG image
/// the frame becomes (silx writes the same three chunks per image).
fn mng_image_chunks(png: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 8; // PNG signature
    while at + 12 <= png.len() {
        let len = u32::from_be_bytes([png[at], png[at + 1], png[at + 2], png[at + 3]]) as usize;
        let end = (at + 12 + len).min(png.len());
        if matches!(&png[at + 4..at + 8], b"IHDR" | b"IDAT" | b"IEND") {
            out.extend_from_slice(&png[at..end]);
        }
        at = end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_matches_the_png_iend_chunk() {
        // The CRC every PNG/MNG IEND chunk carries (CRC-32 of "IEND").
        assert_eq!(crc32(b"IEND"), 0xAE42_6082);
        assert_eq!(png_chunk(b"MEND", b"")[8..], crc32(b"MEND").to_be_bytes());
    }

    #[test]
    fn mng_signature_header_and_footer_match_silx_bytes() {
        // Captured from silx `mng.convert` of one 5x3 image, nb_images=100.
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        assert_eq!(
            hex(&mng_header((5, 3), 100)),
            "8a4d4e470d0a1a0a0000001c4d484452000000050000000300000019000000650000006400000064\
             00000001f211dd2c"
        );
        assert_eq!(hex(&png_chunk(b"MEND", b"")), "000000004d454e442120f7d5");
        let png = png_rgb(&[0; 45], 5, 3).unwrap();
        assert!(
            hex(&mng_image_chunks(&png))
                .starts_with("0000000d4948445200000005000000030802000000d45452af")
        );
    }
}

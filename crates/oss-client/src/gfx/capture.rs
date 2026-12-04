//! `--capture-frames`: every frame drawn during a stretch of play, saved as
//! numbered PNG files with the moment each was drawn, so a video can be made
//! from the game exactly as it rendered.
//!
//! The game runs on the wall clock, so frames are not evenly spaced: the
//! times file says when each one was drawn, and the video is made by picking,
//! for every tick of the video's own frame rate, the frame on screen at that
//! moment. `ffmpeg`'s concat demuxer reads `frames.ffconcat` as it is written
//! here, and its `fps` filter does the picking:
//!
//! ```text
//! ffmpeg -f concat -i frames.ffconcat -vf fps=60 -pix_fmt yuv420p clip.mp4
//! ```
//!
//! Reading a frame back costs the game a wait for the GPU; encoding the PNG
//! happens on worker threads, so the frame rate holds as long as they keep up.
//! When they fall behind the game waits for them rather than drop a frame: a
//! missing frame would be a stutter in the video, a slow one is only a longer
//! gap between two timestamps.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

/// A frame read back from the GPU, waiting to be written.
struct Frame {
    index: u32,
    width: u32,
    height: u32,
    /// Bytes per row in `data`, which the copy pads to the GPU's alignment.
    row: u32,
    bgra: bool,
    data: Vec<u8>,
}

/// Writes frames to a folder on worker threads.
pub struct FrameDump {
    dir: PathBuf,
    sender: Option<SyncSender<Frame>>,
    workers: Vec<JoinHandle<()>>,
    times: std::io::BufWriter<std::fs::File>,
    /// The first frame's time, which the others are counted from.
    first: Option<f64>,
    next: u32,
}

/// Frames waiting for a worker before the game waits too: about a second.
const QUEUE: usize = 48;

impl FrameDump {
    /// Starts a dump into `dir`, which is created if missing.
    pub fn create(dir: &Path) -> std::io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let times = std::io::BufWriter::new(std::fs::File::create(dir.join("frames.txt"))?);
        let (sender, receiver) = sync_channel::<Frame>(QUEUE);
        let receiver = Arc::new(Mutex::new(receiver));
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(2, 8));
        let workers = (0..threads)
            .map(|_| {
                let receiver = Arc::clone(&receiver);
                let dir = dir.to_path_buf();
                std::thread::spawn(move || work(&receiver, &dir))
            })
            .collect();
        Ok(Self {
            dir: dir.to_path_buf(),
            sender: Some(sender),
            workers,
            times,
            first: None,
            next: 0,
        })
    }

    /// Queues one frame, drawn at `at` seconds on any steady clock.
    pub(super) fn push(
        &mut self,
        at: f64,
        width: u32,
        height: u32,
        row: u32,
        bgra: bool,
        data: Vec<u8>,
    ) {
        let first = *self.first.get_or_insert(at);
        let t = at - first;
        let index = self.next;
        self.next += 1;
        if let Err(e) = writeln!(self.times, "{index} {t:.6}") {
            log::warn!("--capture-frames: {e}");
        }
        let frame = Frame {
            index,
            width,
            height,
            row,
            bgra,
            data,
        };
        if let Some(s) = self.sender.as_ref()
            && s.send(frame).is_err()
        {
            log::warn!("--capture-frames: the writers stopped");
        }
    }

    /// Waits for every frame to be written and finishes the concat file.
    pub fn finish(mut self) -> std::io::Result<u32> {
        self.sender = None;
        for w in self.workers.drain(..) {
            let _ = w.join();
        }
        self.times.flush()?;
        let text = std::fs::read_to_string(self.dir.join("frames.txt"))?;
        std::fs::write(self.dir.join("frames.ffconcat"), concat_file(&text))?;
        Ok(self.next)
    }
}

/// The name of frame `index`.
pub fn frame_name(index: u32) -> String {
    format!("frame-{index:06}.png")
}

/// The `ffconcat` text for a times file (`<index> <seconds>` lines): each frame
/// lasts until the next one was drawn. The last is given the average length so
/// it is shown at all, and named twice, which is how the concat demuxer is told
/// that the last duration counts.
pub fn concat_file(times: &str) -> String {
    let frames: Vec<(u32, f64)> = times
        .lines()
        .filter_map(|l| {
            let (i, t) = l.split_once(' ')?;
            Some((i.parse().ok()?, t.parse().ok()?))
        })
        .collect();
    let mut out = String::from("ffconcat version 1.0\n");
    let average = match frames.as_slice() {
        [first, .., last] => (last.1 - first.1) / (frames.len() - 1) as f64,
        _ => 1.0 / 60.0,
    };
    for (n, &(index, t)) in frames.iter().enumerate() {
        let length = frames.get(n + 1).map_or(average, |next| next.1 - t);
        out.push_str(&format!(
            "file '{}'\nduration {length:.6}\n",
            frame_name(index)
        ));
    }
    if let Some(&(index, _)) = frames.last() {
        out.push_str(&format!("file '{}'\n", frame_name(index)));
    }
    out
}

fn work(receiver: &Mutex<Receiver<Frame>>, dir: &Path) {
    loop {
        let frame = {
            let Ok(r) = receiver.lock() else { return };
            match r.recv() {
                Ok(f) => f,
                Err(_) => return,
            }
        };
        let path = dir.join(frame_name(frame.index));
        if let Err(e) = write_png(&path, &frame) {
            log::warn!("--capture-frames {}: {e}", path.display());
        }
    }
}

fn write_png(path: &Path, f: &Frame) -> Result<(), String> {
    let mut rgb = Vec::with_capacity((f.width * f.height * 3) as usize);
    for y in 0..f.height as usize {
        let line = &f.data[y * f.row as usize..y * f.row as usize + f.width as usize * 4];
        for px in line.as_chunks::<4>().0 {
            let [a, b, c, _] = *px;
            rgb.extend_from_slice(&if f.bgra { [c, b, a] } else { [a, b, c] });
        }
    }
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), f.width, f.height);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    let mut writer = enc.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(&rgb).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each frame lasts until the next was drawn; the last gets the average and
    /// is named again so the demuxer keeps its duration.
    #[test]
    fn concat_durations_follow_the_times() {
        let text = concat_file("0 0.000000\n1 0.016000\n2 0.040000\n");
        assert_eq!(
            text,
            "ffconcat version 1.0\n\
             file 'frame-000000.png'\nduration 0.016000\n\
             file 'frame-000001.png'\nduration 0.024000\n\
             file 'frame-000002.png'\nduration 0.020000\n\
             file 'frame-000002.png'\n"
        );
    }

    /// Frames written by the workers come out as PNGs of the right size and
    /// colour, BGRA swapped, with padding rows ignored.
    #[test]
    fn frames_are_written_as_png() {
        let dir = std::env::temp_dir().join(format!("oss-capture-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut dump = FrameDump::create(&dir).unwrap();
        // 2x1 pixels, rows padded to 16 bytes: blue then red, in BGRA.
        let data = vec![255, 0, 0, 255, 0, 0, 255, 255, 9, 9, 9, 9, 9, 9, 9, 9];
        dump.push(5.0, 2, 1, 16, true, data.clone());
        dump.push(5.5, 2, 1, 16, true, data);
        assert_eq!(dump.finish().unwrap(), 2);
        let decoder = png::Decoder::new(std::io::BufReader::new(
            std::fs::File::open(dir.join(frame_name(1))).unwrap(),
        ));
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (2, 1));
        assert_eq!(&buf[..6], &[0, 0, 255, 255, 0, 0]);
        let times = std::fs::read_to_string(dir.join("frames.txt")).unwrap();
        assert_eq!(times, "0 0.000000\n1 0.500000\n");
        assert!(dir.join("frames.ffconcat").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

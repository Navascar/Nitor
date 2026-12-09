//! Пісня для шоу під музику: декодування файлу (symphonia) і відтворення (WASAPI, лише Windows).
//! Потік відтворення сам веде годинник шоу в рушії: `TimelineClock` за позицією звуку.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use nitor_core::Command;

use crate::core::Core;

/// Розкодована пісня: стерео 16 біт і обвідна для малювання хвилі.
pub struct Song {
    /// Відліки L, R, L, R…
    pub pcm: Arc<Vec<i16>>,
    pub rate: u32,
    /// Найгучніше 0..1 за кожні [`PEAK_S`] с.
    pub peaks: Vec<f32>,
}

pub const PEAK_S: f64 = 0.01;

impl Song {
    pub fn duration(&self) -> f64 {
        self.pcm.len() as f64 / 2.0 / self.rate as f64
    }
}

/// Розкодувати файл пісні (mp3, wav, flac, ogg, m4a).
pub fn load(path: &Path) -> Result<Song, String> {
    use symphonia::core::codecs::audio::AudioDecoderOptions;
    use symphonia::core::errors::Error;
    use symphonia::core::formats::probe::Hint;
    use symphonia::core::formats::{FormatOptions, TrackType};
    use symphonia::core::io::MediaSourceStream;

    let file = std::fs::File::open(path).map_err(|e| format!("не вдалося відкрити файл: {e}"))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let unsupported = |_| "формат файлу не підтримується (потрібен mp3, wav, flac, ogg чи m4a)".to_string();
    let mut format = symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), Default::default())
        .map_err(unsupported)?;
    let track = format.default_track(TrackType::Audio).ok_or("у файлі немає звуку")?;
    let params = track.codec_params.as_ref().and_then(|p| p.audio()).ok_or("у файлі немає звуку")?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(unsupported)?;
    let id = track.id;
    let mut pcm: Vec<i16> = vec![];
    let mut rate = 0;
    let mut buf: Vec<f32> = vec![];
    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) | Err(Error::ResetRequired) => break,
            Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(format!("файл пошкоджено: {e}")),
        };
        if packet.track_id != id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            // зіпсований шматок — пропускаємо, як програвачі
            Err(Error::DecodeError(_) | Error::IoError(_)) => continue,
            Err(e) => return Err(format!("файл пошкоджено: {e}")),
        };
        let ch = decoded.spec().channels().count().max(1);
        rate = decoded.spec().rate();
        buf.clear();
        decoded.copy_to_vec_interleaved(&mut buf);
        // моно — в обидва канали, більше двох — лише перші два
        for f in buf.chunks_exact(ch) {
            let (l, r) = (f[0], f[if ch > 1 { 1 } else { 0 }]);
            pcm.push((l.clamp(-1.0, 1.0) * 32767.0) as i16);
            pcm.push((r.clamp(-1.0, 1.0) * 32767.0) as i16);
        }
    }
    if pcm.is_empty() || rate == 0 {
        return Err("у файлі немає звуку".into());
    }
    Ok(Song { peaks: peaks(&pcm, rate), pcm: Arc::new(pcm), rate })
}

fn peaks(pcm: &[i16], rate: u32) -> Vec<f32> {
    let step = ((rate as f64 * PEAK_S) as usize).max(1) * 2;
    pcm.chunks(step).map(|c| c.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0) as f32 / 32768.0).collect()
}

/// Пісня, що грає; зупиняється при знищенні (і гасить шоу в рушії).
pub struct Player {
    stop: Arc<AtomicBool>,
    /// Позиція в пісні, с (біти f64).
    pos: Arc<AtomicU64>,
    done: Arc<AtomicBool>,
    pub error: Arc<Mutex<String>>,
}

impl Player {
    pub fn start(core: Core, song: &Song, from: f64) -> Player {
        let stop = Arc::new(AtomicBool::new(false));
        let pos = Arc::new(AtomicU64::new(from.to_bits()));
        let done = Arc::new(AtomicBool::new(false));
        let error = Arc::new(Mutex::new(String::new()));
        let (s, p, d, e) = (stop.clone(), pos.clone(), done.clone(), error.clone());
        let (pcm, rate) = (song.pcm.clone(), song.rate);
        let spawned = std::thread::Builder::new().name("song".into()).spawn(move || {
            let at = |sec: f64| {
                p.store(sec.to_bits(), Ordering::Relaxed);
                let _ = core.send(Command::TimelineClock(Some(core.now() - sec)));
            };
            if let Err(err) = run(&pcm, rate, from, &s, at) {
                log::warn!("Пісня не грає: {err}");
                *e.lock().unwrap() = err;
            }
            let _ = core.send(Command::TimelineClock(None));
            d.store(true, Ordering::Relaxed);
        });
        if spawned.is_err() {
            *error.lock().unwrap() = "не вдалося запустити потік звуку".into();
            done.store(true, Ordering::Relaxed);
        }
        Player { stop, pos, done, error }
    }

    pub fn pos(&self) -> f64 {
        f64::from_bits(self.pos.load(Ordering::Relaxed))
    }

    /// Пісня дограла (або не змогла грати).
    pub fn done(&self) -> bool {
        self.done.load(Ordering::Relaxed)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Відтворення з `from` с; `at(с)` — поточна позиція (~кожні 10 мс), щоб світло йшло за звуком.
#[cfg(windows)]
fn run(pcm: &[i16], rate: u32, from: f64, stop: &AtomicBool, mut at: impl FnMut(f64)) -> Result<(), String> {
    use wasapi::{DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat, initialize_mta};

    let e = |err: wasapi::WasapiError| err.to_string();
    let _ = initialize_mta();
    let device = DeviceEnumerator::new().map_err(e)?.get_default_device(Direction::Render).map_err(e)?;
    let mut client = device.get_iaudioclient().map_err(e)?;
    let fmt = WaveFormat::new(16, 16, SampleType::Int, rate as usize, 2, None);
    // 100 мс буфера: опитування кожні 10 мс встигає його доливати
    let mode = StreamMode::PollingShared { autoconvert: true, buffer_duration_hns: 1_000_000 };
    client.initialize_client(&fmt, Direction::Render, mode, None).map_err(e)?;
    let render = client.get_audiorenderclient().map_err(e)?;
    let clock = client.get_audioclock().map_err(e)?;
    let freq = clock.get_frequency().map_err(e)? as f64;
    let mut i = ((from * rate as f64) as usize * 2).min(pcm.len());
    let mut bytes = vec![];
    let mut write = |i: &mut usize| -> Result<(), String> {
        let free = client.get_available_space_in_frames().map_err(e)? as usize;
        let n = free.min((pcm.len() - *i) / 2);
        bytes.clear();
        bytes.extend(pcm[*i..*i + n * 2].iter().flat_map(|s| s.to_le_bytes()));
        render.write_to_device(&bytes, None).map_err(e)?;
        *i += n * 2;
        Ok(())
    };
    write(&mut i)?;
    client.start_stream().map_err(e)?;
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(10));
        let (played, _) = clock.get_position().map_err(e)?;
        at(from + played as f64 / freq);
        if i >= pcm.len() {
            if client.get_current_padding().map_err(e)? == 0 {
                break;
            }
            continue;
        }
        write(&mut i)?;
    }
    let _ = client.stop_stream();
    Ok(())
}

/// Без Windows звуку немає: шоу йде за годинником (світло можна перевірити й без пісні).
#[cfg(not(windows))]
fn run(pcm: &[i16], rate: u32, from: f64, stop: &AtomicBool, mut at: impl FnMut(f64)) -> Result<(), String> {
    let end = pcm.len() as f64 / 2.0 / rate as f64;
    let t0 = std::time::Instant::now();
    while !stop.load(Ordering::Relaxed) {
        let t = from + t0.elapsed().as_secs_f64();
        if t >= end {
            break;
        }
        at(t);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn decodes_wav_to_stereo() {
        // 0,5 с моно 8 кГц: тиша, потім повна гучність
        let n = 4000u32;
        let mut wav = vec![];
        wav.extend(b"RIFF");
        wav.extend((36 + n * 2).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend(1u16.to_le_bytes());
        wav.extend(1u16.to_le_bytes());
        wav.extend(8000u32.to_le_bytes());
        wav.extend(16000u32.to_le_bytes());
        wav.extend(2u16.to_le_bytes());
        wav.extend(16u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend((n * 2).to_le_bytes());
        for k in 0..n {
            wav.extend((if k < n / 2 { 0i16 } else { 32767 }).to_le_bytes());
        }
        let dir = tempfile_dir();
        let path = dir.join("t.wav");
        std::fs::write(&path, wav).unwrap();
        let song = super::load(&path).unwrap();
        assert_eq!(song.rate, 8000);
        assert!((song.duration() - 0.5).abs() < 1e-9);
        assert_eq!(song.peaks.len(), 50);
        assert!(song.peaks[0] < 0.01 && song.peaks[49] > 0.99);
        assert!(super::load(&dir.join("нема.mp3")).is_err());
    }

    fn tempfile_dir() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("nitor-song-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }
}

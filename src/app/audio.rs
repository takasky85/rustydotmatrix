//! Playing the printer noise: a thread that synthesises a few hundredths of a second ahead of the picture.
use retroimpact::playback::Timeline;
#[cfg(not(windows))]
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone, Copy)]
struct Cue {
    t: f64,
    at: Instant,
    speed: f64,
    playing: bool,
    volume: f32,
}

#[cfg(windows)]
pub use win::Audio;

#[cfg(windows)]
mod win {
    use super::{Cue, Timeline};
    use retroimpact::sound::Synth;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Media::Audio::{
        waveOutClose, waveOutOpen, waveOutPrepareHeader, waveOutReset, waveOutUnprepareHeader, waveOutWrite, CALLBACK_NULL, HWAVEOUT, WAVEFORMATEX, WAVEHDR, WAVE_FORMAT_PCM, WAVE_MAPPER, WHDR_DONE,
    };

    const RATE: u32 = 44_100;
    const BLOCK: usize = 882; // 20 ms
    const BLOCKS: usize = 5;
    /// How far ahead of what is heard the synthesiser works.
    const AHEAD_S: f64 = (BLOCK * (BLOCKS - 1)) as f64 / RATE as f64;
    /// A cue older than this means the window has stopped drawing (minimised): fall silent.
    const STALE: Duration = Duration::from_millis(400);

    pub struct Audio {
        cue: Arc<Mutex<Cue>>,
        quit: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl Audio {
        pub fn start(tl: Arc<Timeline>) -> Result<Audio, String> {
            let cue = Arc::new(Mutex::new(Cue { t: 0.0, at: Instant::now(), speed: 1.0, playing: false, volume: 0.5 }));
            let quit = Arc::new(AtomicBool::new(false));
            let (ready, started) = std::sync::mpsc::channel();
            let (c, q) = (cue.clone(), quit.clone());
            let thread = std::thread::spawn(move || run(tl, c, q, ready));
            match started.recv() {
                Ok(Ok(())) => Ok(Audio { cue, quit, thread: Some(thread) }),
                Ok(Err(e)) => Err(e),
                Err(_) => Err("the sound thread stopped".into()),
            }
        }

        /// Tell the sound where the picture is. Call every frame.
        pub fn cue(&self, t: f64, speed: f64, playing: bool, volume: f32) {
            *self.cue.lock().unwrap() = Cue { t, at: Instant::now(), speed, playing, volume };
        }
    }

    impl Drop for Audio {
        fn drop(&mut self) {
            self.quit.store(true, Ordering::Relaxed);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    fn run(tl: Arc<Timeline>, cue: Arc<Mutex<Cue>>, quit: Arc<AtomicBool>, ready: std::sync::mpsc::Sender<Result<(), String>>) {
        let format = WAVEFORMATEX { wFormatTag: WAVE_FORMAT_PCM as u16, nChannels: 1, nSamplesPerSec: RATE, nAvgBytesPerSec: RATE * 2, nBlockAlign: 2, wBitsPerSample: 16, cbSize: 0 };
        let mut out: HWAVEOUT = std::ptr::null_mut();
        // SAFETY: plain waveOut use; the buffers and headers below outlive the device, which is reset and closed first.
        let code = unsafe { waveOutOpen(&mut out, WAVE_MAPPER, &format, 0, 0, CALLBACK_NULL) };
        if code != 0 {
            let _ = ready.send(Err(format!("no sound device (error {code})")));
            return;
        }
        let size = std::mem::size_of::<WAVEHDR>() as u32;
        let mut buffers: Vec<Vec<i16>> = (0..BLOCKS).map(|_| vec![0i16; BLOCK]).collect();
        let mut headers: Vec<WAVEHDR> = buffers
            .iter_mut()
            .map(|b| {
                let mut h: WAVEHDR = unsafe { std::mem::zeroed() };
                h.lpData = b.as_mut_ptr().cast();
                h.dwBufferLength = (BLOCK * 2) as u32;
                h
            })
            .collect();
        for h in &mut headers {
            unsafe { waveOutPrepareHeader(out, h, size) };
        }
        let _ = ready.send(Ok(()));
        let mut synth = Synth::new(tl, RATE);
        let mut wave = vec![0.0f32; BLOCK];
        let mut queued = [false; BLOCKS];
        let mut next = 0;
        while !quit.load(Ordering::Relaxed) {
            // the driver sets the flag from its own thread
            // the header is packed, so it is copied out whole
            let header = unsafe { std::ptr::read_volatile(&headers[next]) };
            let done = { header.dwFlags } & WHDR_DONE != 0;
            if queued[next] && !done {
                std::thread::sleep(Duration::from_millis(4));
                continue;
            }
            let c = *cue.lock().unwrap();
            let playing = c.playing && c.at.elapsed() < STALE;
            if playing {
                let expected = c.t + (c.at.elapsed().as_secs_f64() + AHEAD_S) * c.speed;
                if (synth.cursor - expected).abs() > 0.12 * c.speed + 0.03 {
                    synth.seek(expected);
                }
            }
            synth.render(&mut wave, if playing { c.speed } else { 0.0 });
            for (d, s) in buffers[next].iter_mut().zip(&wave) {
                *d = (s * c.volume.clamp(0.0, 1.0) * 32000.0) as i16;
            }
            unsafe { waveOutWrite(out, &mut headers[next], size) };
            queued[next] = true;
            next = (next + 1) % BLOCKS;
        }
        unsafe {
            waveOutReset(out);
            for h in &mut headers {
                waveOutUnprepareHeader(out, h, size);
            }
            waveOutClose(out);
        }
    }
}

#[cfg(not(windows))]
pub struct Audio;

#[cfg(not(windows))]
impl Audio {
    pub fn start(_tl: Arc<Timeline>) -> Result<Audio, String> {
        Err("sound is only available on Windows so far".into())
    }
    pub fn cue(&self, t: f64, speed: f64, playing: bool, volume: f32) {
        let _ = Cue { t, at: Instant::now(), speed, playing, volume };
    }
}

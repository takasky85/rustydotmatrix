//! The noise of a dot-matrix printer, made from what the playback is doing.
//!
//! Every firing of the head is a tiny hammer blow that rings the case and the mechanism (a bank of resonators). Because
//! the blows come from the real dot columns, text chatters in the rhythm of its letters and graphics rasp. Under that are
//! the carriage motor, whose pitch follows the head, the knock of the carriage turning round, and the stepper motor
//! ratcheting the paper.
use crate::playback::{State, Timeline};
use std::sync::Arc;

/// A ringing resonance (two-pole band pass).
#[derive(Clone, Copy)]
struct Ring {
    a1: f32,
    a2: f32,
    gain: f32,
    y1: f32,
    y2: f32,
    x1: f32,
    x2: f32,
}

impl Ring {
    fn new(freq: f32, width: f32, gain: f32, rate: f32) -> Ring {
        let r = (-std::f32::consts::PI * width / rate).exp();
        let w = std::f32::consts::TAU * freq / rate;
        Ring { a1: 2.0 * r * w.cos(), a2: -r * r, gain: gain * (1.0 - r * r).sqrt(), y1: 0.0, y2: 0.0, x1: 0.0, x2: 0.0 }
    }

    fn run(&mut self, x: f32) -> f32 {
        let y = self.a1 * self.y1 + self.a2 * self.y2 + (x - self.x2) * 0.5;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        // keep silence silent rather than full of denormals
        self.y1 = if y.abs() < 1e-12 { 0.0 } else { y };
        self.y1 * self.gain
    }
}

/// The most firings a second that can still be heard apart; faster ones are merged (fast playback).
const MAX_BLOWS_HZ: f64 = 1900.0;

pub struct Synth {
    tl: Arc<Timeline>,
    rate: f32,
    /// Position in printer seconds.
    pub cursor: f64,
    next: usize,
    noise: u32,
    /// Head blows, carriage knocks and paper steps ring different parts.
    head: [Ring; 6],
    body: [Ring; 3],
    click: f32,
    knock: f32,
    pending: f32,
    since_blow: f32,
    motor_phase: f32,
    motor_level: f32,
    motor_freq: f32,
    rumble: f32,
    step_phase: f32,
    state: State,
    room: Vec<f32>,
    room_at: usize,
    dc_x: f32,
    dc_y: f32,
}

impl Synth {
    pub fn new(tl: Arc<Timeline>, rate: u32) -> Synth {
        let r = rate as f32;
        let ring = |f, w, g| Ring::new(f, w, g, r);
        Synth {
            tl,
            rate: r,
            cursor: 0.0,
            next: 0,
            noise: 0x1234_5678,
            head: [ring(410.0, 130.0, 0.55), ring(960.0, 220.0, 0.55), ring(1850.0, 300.0, 0.85), ring(2750.0, 380.0, 1.0), ring(4100.0, 650.0, 0.8), ring(6600.0, 1500.0, 0.55)],
            body: [ring(115.0, 55.0, 1.0), ring(265.0, 90.0, 0.8), ring(720.0, 210.0, 0.5)],
            click: 0.0,
            knock: 0.0,
            pending: 0.0,
            since_blow: 1.0,
            motor_phase: 0.0,
            motor_level: 0.0,
            motor_freq: 100.0,
            rumble: 0.0,
            step_phase: 0.0,
            state: State::default(),
            room: vec![0.0; (rate as usize / 25).max(1)],
            room_at: 0,
            dc_x: 0.0,
            dc_y: 0.0,
        }
    }

    /// Go to another moment of the print.
    pub fn seek(&mut self, t: f64) {
        self.cursor = t;
        self.next = self.tl.strikes.partition_point(|s| s.t < t);
        self.state = self.tl.state(t);
        self.pending = 0.0;
    }

    /// White noise in -1..1.
    fn white(&mut self) -> f32 {
        self.noise ^= self.noise << 13;
        self.noise ^= self.noise >> 17;
        self.noise ^= self.noise << 5;
        (self.noise as f32 / u32::MAX as f32) * 2.0 - 1.0
    }

    /// Fill `out` with mono samples while the print runs `speed` times as fast as real life; 0 lets the sound die away.
    pub fn render(&mut self, out: &mut [f32], speed: f64) {
        let dt = speed / self.rate as f64;
        let tl = self.tl.clone();
        let click_decay = (-1.0 / (0.00022 * self.rate)).exp();
        let knock_decay = (-1.0 / (0.0016 * self.rate)).exp();
        // faster playback packs more blows together; keep it from only getting louder
        let level = speed.max(1.0).powf(-0.12) as f32;
        for (i, sample) in out.iter_mut().enumerate() {
            let moving = speed > 0.0;
            if i % 64 == 0 {
                let before = self.state;
                self.state = if moving { tl.state(self.cursor) } else { State { sheet: before.sheet, pass: before.pass, ..Default::default() } };
                // a new pass that runs the other way: the carriage turns round
                if moving && self.state.pass != before.pass && tl.passes.get(self.state.pass).map(|p| p.dir) != tl.passes.get(before.pass).map(|p| p.dir) && speed < 6.0 {
                    self.knock += 0.55;
                }
            }
            if moving {
                self.cursor += dt;
                while self.next < tl.strikes.len() && tl.strikes[self.next].t < self.cursor {
                    let pins = tl.strikes[self.next].pins as f32;
                    // more pins, louder, but not in proportion: they strike as one
                    self.pending = (self.pending * self.pending + 0.12 + pins.min(24.0) / 8.0).sqrt().min(2.0);
                    self.next += 1;
                }
            }
            let impact = tl.mech.impact;
            self.since_blow += 1.0 / self.rate;
            if self.pending > 0.0 && self.since_blow as f64 >= 1.0 / MAX_BLOWS_HZ {
                let wobble = 1.0 + 0.22 * self.white();
                self.click += self.pending * wobble * level;
                self.pending = 0.0;
                self.since_blow = 0.0;
            }
            let n = self.white();
            let blow = self.click * (0.45 + 0.55 * n);
            self.click *= click_decay;
            let mut head = 0.0;
            for r in &mut self.head {
                head += r.run(blow);
            }
            head += blow * 0.10;
            // a thermal head makes next to no noise
            head *= if impact { 0.62 } else { 0.02 };

            // paper: a stepper motor, one small knock a step
            if self.state.feed_v > 0.05 {
                let steps_hz = (self.state.feed_v * 144.0).clamp(90.0, 620.0) as f32 * speed.max(1.0).powf(0.15) as f32;
                self.step_phase += steps_hz / self.rate;
                if self.step_phase >= 1.0 {
                    self.step_phase -= 1.0;
                    self.knock += 0.30 * (1.0 + 0.3 * self.white());
                }
            }
            let thud = self.knock * (0.6 + 0.4 * self.white());
            self.knock *= knock_decay;
            let mut body = 0.0;
            for r in &mut self.body {
                body += r.run(thud);
            }
            // the blows shake the case as well
            body = body * 0.75 + self.head[0].y1 * 0.05;

            // carriage motor and belt
            let v = self.state.head_v.abs() as f32;
            let want = (v / 20.0).min(1.0);
            self.motor_level += (want - self.motor_level) * (60.0 / self.rate);
            if v > 0.1 {
                self.motor_freq += (70.0 + v * 21.0 - self.motor_freq) * (90.0 / self.rate);
            }
            self.motor_phase = (self.motor_phase + self.motor_freq / self.rate).fract();
            let a = self.motor_phase * std::f32::consts::TAU;
            let whine = a.sin() * 0.55 + (2.0 * a).sin() * 0.25 + (5.0 * a).sin() * 0.14 + (11.0 * a).sin() * 0.06;
            self.rumble += (self.white() - self.rumble) * 0.06;
            let motor = self.motor_level * (whine * 0.035 + self.rumble * 0.12);

            // a small hard room, and the printer's own hollow case
            let dry = head + body + motor;
            let len = self.room.len();
            let early = self.room[(self.room_at + len - len * 7 / 25) % len];
            let late = self.room[(self.room_at + len - len * 17 / 25) % len];
            self.room[self.room_at] = dry + late * 0.22;
            self.room_at = (self.room_at + 1) % len;
            let wet = dry + early * 0.22 + late * 0.14;
            // no constant offset, and never clipped hard
            self.dc_y = wet - self.dc_x + 0.995 * self.dc_y;
            self.dc_x = wet;
            let y = if self.dc_y.abs() < 1e-9 { 0.0 } else { self.dc_y };
            *sample = (y * 0.9).tanh();
        }
    }
}

/// A 16-bit mono WAV file.
pub fn wav_bytes(samples: &[f32], rate: u32) -> Vec<u8> {
    let data = samples.len() as u32 * 2;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emu::emulate::emulate;
    use crate::emu::model::EmuOptions;
    use crate::emu::settings::RenderSettings;

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    #[test]
    fn it_chatters_while_printing_and_dies_away_when_paused() {
        let text = b"THE QUICK BROWN FOX JUMPS OVER THE LAZY DOG 0123456789\r\n".repeat(8);
        let doc = emulate(&text, &EmuOptions { printer: "epson_fx".into(), ..Default::default() });
        let tl = Arc::new(Timeline::build(&doc, &[0], &RenderSettings::default()));
        let rate = 22050;
        let mut synth = Synth::new(tl.clone(), rate);
        let mut run = vec![0.0; (rate as f64 * tl.duration.min(3.0)) as usize];
        synth.render(&mut run, 1.0);
        assert!(run.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
        let loud = rms(&run[rate as usize / 2..]);
        assert!(loud > 0.03 && loud < 0.5, "{loud}");
        let mut rest = vec![0.0; rate as usize];
        synth.render(&mut rest, 0.0);
        assert!(rms(&rest[rate as usize / 2..]) < 0.002);
        // flat out is still a sane signal
        synth.seek(0.0);
        let mut fast = vec![0.0; rate as usize];
        synth.render(&mut fast, 100.0);
        assert!(fast.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
        assert_eq!(wav_bytes(&fast, rate).len(), 44 + 2 * fast.len());
    }
}

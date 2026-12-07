//! Mixes playing sounds into the output, and runs it on a thread of its
//! own: into the sound device, or into a null sink that discards it.
//!
//! The game thread sends [`Msg`]s over a channel; the mixer reads them at
//! the start of each buffer it fills, so the game never waits for audio.
//! The mixer holds at most [`MAX_VOICES`] sounds at once. When all are
//! busy, a new sound takes the place of the quietest one left, if it is
//! louder.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::Duration;

use super::synth::{Bank, Cue, RATE};

/// Sounds playing at once at most.
pub const MAX_VOICES: usize = 24;
/// Per-sample step of the master volume towards its target, so a change
/// does not click.
const VOLUME_SLEW: f32 = 1.0 / 2_000.0;

/// A sound to start.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Play {
    pub cue: Cue,
    pub variant: usize,
    /// Gain on each side.
    pub left: f32,
    pub right: f32,
    /// Playback speed: above 1 is faster and higher.
    pub rate: f32,
}

/// What the game sends the mixer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Msg {
    Play(Play),
    /// The master volume, 0 for silence.
    Volume(f32),
}

struct Voice {
    samples: Arc<[f32]>,
    pos: f64,
    step: f64,
    left: f32,
    right: f32,
}

impl Voice {
    /// How loud the voice still is, roughly: its gain times the share of
    /// the sound left, since every sound decays.
    fn weight(&self) -> f32 {
        let left = 1.0 - (self.pos / self.samples.len() as f64) as f32;
        self.left.max(self.right) * left
    }
}

pub struct Mixer {
    bank: Bank,
    voices: Vec<Voice>,
    /// Output sample rate.
    out_rate: u32,
    volume: f32,
    target_volume: f32,
}

impl Mixer {
    /// A mixer for output at `out_rate` Hz, synthesising every sound.
    pub fn new(out_rate: u32, volume: f32) -> Self {
        let t = std::time::Instant::now();
        let bank = Bank::new();
        bevy::log::info!(
            "audio: {:.1} MB of sounds synthesised in {:.0?}",
            (bank.samples() * 4) as f64 / f64::from(1 << 20),
            t.elapsed()
        );
        Self {
            bank,
            voices: Vec::with_capacity(MAX_VOICES),
            out_rate: out_rate.max(1),
            volume,
            target_volume: volume,
        }
    }

    #[cfg(test)]
    pub fn voices(&self) -> usize {
        self.voices.len()
    }

    pub fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Play(p) => {
                self.play(p);
            }
            Msg::Volume(v) => self.target_volume = v.clamp(0.0, 1.0),
        }
    }

    /// Starts a sound. Returns whether it got a voice.
    pub fn play(&mut self, p: Play) -> bool {
        let samples = self.bank.get(p.cue, p.variant).clone();
        let voice = Voice {
            samples,
            pos: 0.0,
            step: f64::from(p.rate.clamp(0.25, 4.0)) * f64::from(RATE) / f64::from(self.out_rate),
            left: p.left.clamp(0.0, 2.0),
            right: p.right.clamp(0.0, 2.0),
        };
        if self.voices.len() < MAX_VOICES {
            self.voices.push(voice);
            return true;
        }
        let quietest = self
            .voices
            .iter()
            .enumerate()
            .min_by(|a, b| a.1.weight().total_cmp(&b.1.weight()))
            .map(|(k, v)| (k, v.weight()));
        match quietest {
            Some((k, w)) if voice.weight() > w => {
                self.voices[k] = voice;
                true
            }
            _ => false,
        }
    }

    /// Fills `out`, interleaved with `channels` channels, with the mix.
    /// Stereo goes to the first two channels; a mono device gets both
    /// sides summed.
    pub fn render(&mut self, out: &mut [f32], channels: usize) {
        let channels = channels.max(1);
        for frame in out.chunks_mut(channels) {
            let (mut l, mut r) = (0.0f32, 0.0f32);
            for v in &mut self.voices {
                let i = v.pos as usize;
                let Some(&a) = v.samples.get(i) else {
                    continue;
                };
                let b = v.samples.get(i + 1).copied().unwrap_or(0.0);
                let s = a + (b - a) * (v.pos - i as f64) as f32;
                l += s * v.left;
                r += s * v.right;
                v.pos += v.step;
            }
            self.volume += (self.target_volume - self.volume).clamp(-VOLUME_SLEW, VOLUME_SLEW);
            let (l, r) = (soft_clip(l * self.volume), soft_clip(r * self.volume));
            match frame {
                [m] => *m = 0.5 * (l + r),
                [a, b, rest @ ..] => {
                    *a = l;
                    *b = r;
                    rest.fill(0.0);
                }
                [] => {}
            }
        }
        self.voices.retain(|v| (v.pos as usize) < v.samples.len());
    }
}

/// A smooth limiter: near-linear for quiet signals, never past ±1.
fn soft_clip(x: f32) -> f32 {
    let x = x.clamp(-3.0, 3.0);
    (x * (27.0 + x * x) / (27.0 + 9.0 * x * x)).clamp(-1.0, 1.0)
}

/// Where the mix goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sink {
    /// The default sound device.
    Device,
    /// A thread that mixes in real time and discards the result, opening
    /// no device: for offscreen runs and tests.
    Null,
    /// No mixing at all.
    Off,
}

/// The game's end of the mixer: a channel to it, and to keep its thread
/// running. Dropping it stops the thread.
pub struct Output {
    to_mixer: Option<Sender<Msg>>,
    /// Where the mix goes. The device opens on the audio thread, which
    /// reports whether it did.
    pub sink: Sink,
}

impl Output {
    pub fn send(&self, msg: Msg) {
        if let Some(tx) = &self.to_mixer {
            // The mixer stops only if its device failed; then sounds are
            // lost, which is harmless.
            let _ = tx.send(msg);
        }
    }

    /// Starts mixing into `sink` at master volume `volume`.
    pub fn start(sink: Sink, volume: f32) -> Self {
        // Tests never open a device, whatever they ask for.
        let sink = if cfg!(test) && sink == Sink::Device {
            Sink::Null
        } else {
            sink
        };
        let (tx, rx) = channel();
        let started = match sink {
            Sink::Off => return Self::off(),
            Sink::Null => std::thread::Builder::new()
                .name("audio (null)".into())
                .spawn(move || run_null(rx, volume))
                .is_ok(),
            Sink::Device => std::thread::Builder::new()
                .name("audio".into())
                .spawn(move || device::run(rx, volume))
                .is_ok(),
        };
        if !started {
            return Self::off();
        }
        Self {
            to_mixer: Some(tx),
            sink,
        }
    }

    fn off() -> Self {
        Self {
            to_mixer: None,
            sink: Sink::Off,
        }
    }

    pub fn is_on(&self) -> bool {
        self.to_mixer.is_some()
    }
}

/// Buffer length of the null sink, as a device might use.
const NULL_BUFFER: Duration = Duration::from_millis(10);

/// Mixes in real time into a buffer that is thrown away, until the game's
/// end of the channel is dropped.
fn run_null(rx: Receiver<Msg>, volume: f32) {
    let mut mixer = Mixer::new(RATE, volume);
    let frames = (RATE as usize * NULL_BUFFER.as_millis() as usize) / 1_000;
    let mut buf = vec![0.0f32; 2 * frames];
    loop {
        if !drain(&rx, &mut mixer) {
            return;
        }
        mixer.render(&mut buf, 2);
        std::thread::sleep(NULL_BUFFER);
    }
}

/// Hands the mixer every message waiting. Returns false once the game's
/// end has gone.
fn drain(rx: &Receiver<Msg>, mixer: &mut Mixer) -> bool {
    loop {
        match rx.try_recv() {
            Ok(m) => mixer.handle(m),
            Err(TryRecvError::Empty) => return true,
            Err(TryRecvError::Disconnected) => return false,
        }
    }
}

/// The sound device, through `cpal`.
mod device {
    use std::sync::mpsc::{Receiver, Sender, channel};

    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};

    use super::{Mixer, Msg, drain};

    /// Opens the default output device and mixes into it until the game's
    /// end of `rx` is dropped.
    pub fn run(rx: Receiver<Msg>, volume: f32) {
        let (stream, done) = match open(rx, volume) {
            Ok(x) => x,
            Err(e) => {
                bevy::log::warn!("audio: no sound: {e}");
                return;
            }
        };
        bevy::log::info!("audio: sound on; M toggles it, PageUp and PageDown set the volume");
        // The callback reports when the game's end has gone.
        let _ = done.recv();
        drop(stream);
    }

    fn open(rx: Receiver<Msg>, volume: f32) -> Result<(cpal::Stream, Receiver<()>), String> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or("no output device")?;
        let supported = device.default_output_config().map_err(|e| e.to_string())?;
        let format = supported.sample_format();
        let config: StreamConfig = supported.into();
        let (done_tx, done_rx) = channel();
        let stream = match format {
            SampleFormat::F32 => build::<f32>(&device, &config, rx, volume, done_tx),
            SampleFormat::I16 => build::<i16>(&device, &config, rx, volume, done_tx),
            SampleFormat::U16 => build::<u16>(&device, &config, rx, volume, done_tx),
            SampleFormat::I32 => build::<i32>(&device, &config, rx, volume, done_tx),
            f => Err(format!("unsupported sample format {f:?}")),
        }?;
        stream.play().map_err(|e| e.to_string())?;
        Ok((stream, done_rx))
    }

    fn build<T: SizedSample + FromSample<f32>>(
        device: &cpal::Device,
        config: &StreamConfig,
        rx: Receiver<Msg>,
        volume: f32,
        done: Sender<()>,
    ) -> Result<cpal::Stream, String> {
        let channels = usize::from(config.channels);
        let mut mixer = Mixer::new(config.sample_rate, volume);
        let mut buf: Vec<f32> = Vec::new();
        let mut open = true;
        device
            .build_output_stream(
                config,
                move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
                    if open && !drain(&rx, &mut mixer) {
                        open = false;
                        let _ = done.send(());
                    }
                    buf.resize(out.len(), 0.0);
                    mixer.render(&mut buf, channels);
                    for (o, &x) in out.iter_mut().zip(&buf) {
                        *o = T::from_sample(x);
                    }
                },
                |e| eprintln!("audio: {e}"),
                None,
            )
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn play(cue: Cue, gain: f32) -> Play {
        Play {
            cue,
            variant: 0,
            left: gain,
            right: gain,
            rate: 1.0,
        }
    }

    #[test]
    fn the_voice_limit_caps_concurrent_sounds() {
        let mut m = Mixer::new(RATE, 1.0);
        for k in 0..100 {
            m.play(play(Cue::BigBlast, 0.5 + 0.001 * k as f32));
            assert!(m.voices() <= MAX_VOICES);
        }
        assert_eq!(m.voices(), MAX_VOICES);
        // A quiet sound gets no voice from louder ones.
        assert!(!m.play(play(Cue::Cannon, 0.01)));
        // A loud one takes the quietest voice.
        assert!(m.play(play(Cue::Cannon, 1.0)));
        assert_eq!(m.voices(), MAX_VOICES);
    }

    #[test]
    fn voices_free_up_when_their_sounds_end() {
        let mut m = Mixer::new(RATE, 1.0);
        m.play(play(Cue::Move, 1.0));
        let mut buf = vec![0.0; 2 * RATE as usize];
        m.render(&mut buf, 2);
        assert_eq!(m.voices(), 0);
    }

    #[test]
    fn the_mix_stays_within_full_scale() {
        let mut m = Mixer::new(44_100, 1.0);
        for k in 0..MAX_VOICES {
            m.play(Play {
                rate: 0.8 + 0.02 * k as f32,
                ..play(Cue::ALL[k % Cue::COUNT], 2.0)
            });
        }
        let mut buf = vec![0.0; 2 * 4_410];
        m.render(&mut buf, 2);
        let peak = buf.iter().fold(0.0f32, |p, x| p.max(x.abs()));
        assert!(peak <= 1.0 && peak > 0.5, "peak {peak}");
        assert!(buf.iter().all(|x| x.is_finite()));
    }

    #[test]
    fn panning_and_mono_and_extra_channels() {
        let mut m = Mixer::new(RATE, 1.0);
        m.play(Play {
            right: 0.0,
            ..play(Cue::Cannon, 1.0)
        });
        let mut buf = vec![0.0; 4 * 2_000];
        m.render(&mut buf, 4);
        let energy = |c: usize| buf.iter().skip(c).step_by(4).map(|x| x * x).sum::<f32>();
        assert!(energy(0) > 0.0);
        assert_eq!((energy(1), energy(2), energy(3)), (0.0, 0.0, 0.0));
        let mut m = Mixer::new(RATE, 1.0);
        m.play(play(Cue::Cannon, 1.0));
        let mut mono = vec![0.0; 2_000];
        m.render(&mut mono, 1);
        assert!(mono.iter().any(|x| x.abs() > 0.1));
    }

    #[test]
    fn volume_zero_is_silent_after_the_slew() {
        let mut m = Mixer::new(RATE, 1.0);
        m.handle(Msg::Volume(0.0));
        m.play(play(Cue::BigBlast, 1.0));
        let mut buf = vec![0.0; 2 * 4_000];
        m.render(&mut buf, 2);
        assert!(buf[2 * 2_500..].iter().all(|&x| x == 0.0));
    }

    #[test]
    fn a_resampled_sound_lasts_in_proportion() {
        // At half the synthesis rate, a sound takes half as many frames.
        let mut m = Mixer::new(RATE / 2, 1.0);
        m.play(play(Cue::Cannon, 1.0));
        let n = Cue::Cannon.render(0).len();
        let mut buf = vec![0.0; 2 * (n / 2 + 2)];
        m.render(&mut buf, 2);
        assert_eq!(m.voices(), 0);
    }

    #[test]
    fn tests_and_null_sinks_open_no_device() {
        // Under test a device request becomes a null sink.
        let out = Output::start(Sink::Device, 1.0);
        assert!(out.is_on() && out.sink == Sink::Null);
        let out = Output::start(Sink::Null, 1.0);
        assert!(out.is_on() && out.sink == Sink::Null);
        out.send(Msg::Play(play(Cue::Cannon, 1.0)));
        let out = Output::start(Sink::Off, 1.0);
        assert!(!out.is_on() && out.sink == Sink::Off);
    }
}

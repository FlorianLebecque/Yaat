//! The pop an agent plays when it finishes or needs you. GPUI-free.
//!
//! It can sound often, so it is one short, round pop: a pure sine, no
//! overtones, fading out. "Finished" slides slightly down, "needs you"
//! slightly up. Pitch tells the agents apart: each agent is a voice, moved
//! by a few semitones from the others.

/// Samples per second of every pop.
pub const SAMPLE_RATE: u32 = 44_100;

/// How long a pop lasts, in seconds.
const LENGTH: f32 = 0.09;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tune {
    /// The agent's turn ended.
    Finished,
    /// The agent waits on you: a permission or a question.
    NeedsYou,
}

/// Each voice's move from the base pitch, in semitones: notes of a major
/// pentatonic scale around it, so any two agents sound well together.
/// Voices past the last share a pitch again.
const VOICES: [i32; 8] = [0, 4, 7, -5, 2, 9, -3, 12];

/// The pop's pitch at its start and its end, as a ratio of the voice's.
fn glide(tune: Tune) -> (f32, f32) {
    match tune {
        Tune::Finished => (1.12, 0.94),
        Tune::NeedsYou => (0.94, 1.12),
    }
}

/// The frequency of a note `semitones` from C5 (523.25 Hz).
fn frequency(semitones: i32) -> f32 {
    523.25 * 2f32.powf(semitones as f32 / 12.)
}

/// The voices taken by open agents.
static TAKEN: std::sync::Mutex<Vec<bool>> = std::sync::Mutex::new(Vec::new());

/// An open agent's voice: the lowest one free when it opened, so the agents
/// on screen keep the pitches they started with; given back when dropped.
pub struct Voice(usize);

impl Voice {
    pub fn take() -> Self {
        let mut taken = TAKEN.lock().unwrap();
        let ix = taken.iter().position(|t| !t).unwrap_or(taken.len());
        if ix == taken.len() {
            taken.push(true);
        } else {
            taken[ix] = true;
        }
        Voice(ix)
    }

    pub fn play(&self, tune: Tune, volume: f32) {
        if volume > 0. {
            play(tune, self.0, volume);
        }
    }
}

impl Drop for Voice {
    fn drop(&mut self) {
        TAKEN.lock().unwrap()[self.0] = false;
    }
}

/// The pitch move of agent `voice`, in semitones.
pub fn voice_offset(voice: usize) -> i32 {
    VOICES[voice % VOICES.len()]
}

/// `tune` played by agent `voice`, as mono samples in -1..1 at `SAMPLE_RATE`.
pub fn samples(tune: Tune, voice: usize) -> Vec<f32> {
    let f = frequency(voice_offset(voice));
    let (from, to) = glide(tune);
    let rate = SAMPLE_RATE as f32;
    let n = (LENGTH * rate) as usize;
    let mut phase = 0f32;
    (0..n)
        .map(|i| {
            let t = i as f32 / rate;
            let along = i as f32 / n as f32;
            phase += std::f32::consts::TAU * f * (from + (to - from) * along) / rate;
            // A quick rise (no click), then a decay that reaches silence by the end.
            let attack = (t / 0.004).min(1.);
            let decay = (-t / 0.025).exp() * (1. - along);
            0.5 * attack * decay * phase.sin()
        })
        .collect()
}

/// Hands the samples to the audio thread, started on the first pop; it
/// keeps the output open while pops come and lets it go after a quiet
/// moment. No device: that pop is dropped, with a line saying why.
pub fn play(tune: Tune, voice: usize, volume: f32) {
    use std::sync::{mpsc, Mutex};
    static QUEUE: Mutex<Option<mpsc::Sender<Vec<f32>>>> = Mutex::new(None);
    let data: Vec<f32> = samples(tune, voice).into_iter().map(|x| x * volume.clamp(0., 1.)).collect();
    let mut queue = QUEUE.lock().unwrap();
    let tx = queue.get_or_insert_with(|| {
        let (tx, rx) = mpsc::channel::<Vec<f32>>();
        std::thread::Builder::new().name("agent sounds".into()).spawn(move || audio_thread(rx)).expect("spawn the audio thread");
        tx
    });
    let _ = tx.send(data);
}

fn audio_thread(rx: std::sync::mpsc::Receiver<Vec<f32>>) {
    use std::time::Duration;
    let rate = std::num::NonZero::new(SAMPLE_RATE).unwrap();
    // Waiting for the first pop holds no device.
    while let Ok(first) = rx.recv() {
        let mut sink = match rodio::DeviceSinkBuilder::open_default_sink() {
            Ok(sink) => sink,
            Err(e) => {
                eprintln!("agent sound: no audio output: {e}");
                continue;
            }
        };
        sink.log_on_drop(false);
        let mut next = Some(first);
        while let Some(data) = next.take() {
            sink.mixer().add(rodio::buffer::SamplesBuffer::new(std::num::NonZero::<u16>::MIN, rate, data));
            // Quiet for a while (the pop and the device's buffer played out): close it.
            next = rx.recv_timeout(Duration::from_secs(2)).ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tunes_are_quiet_at_the_edges_and_agents_differ_in_pitch() {
        for tune in [Tune::Finished, Tune::NeedsYou] {
            let s = samples(tune, 0);
            assert!(!s.is_empty() && s.len() < SAMPLE_RATE as usize / 5);
            assert!(s.iter().all(|x| x.abs() <= 1.));
            // No click: each tune starts and ends at silence.
            assert!(s[0].abs() < 1e-3 && s[s.len() - 1].abs() < 1e-3);
        }
        // Shapes: finished falls, needs you rises.
        let (a, b) = glide(Tune::Finished);
        assert!(a > b);
        let (a, b) = glide(Tune::NeedsYou);
        assert!(a < b);
        // Every agent up to the last voice has its own pitch.
        let mut offsets: Vec<i32> = (0..VOICES.len()).map(voice_offset).collect();
        offsets.sort();
        offsets.dedup();
        assert_eq!(offsets.len(), VOICES.len());
        assert_eq!(voice_offset(VOICES.len()), voice_offset(0));
    }

    #[test]
    fn an_agent_takes_the_lowest_free_voice() {
        let a = Voice::take();
        let b = Voice::take();
        assert_ne!(a.0, b.0);
        let freed = a.0;
        drop(a);
        assert_eq!(Voice::take().0, freed);
    }

    /// Listen: `cargo test -p yaat agent_sounds -- --ignored`.
    #[test]
    #[ignore = "plays sound"]
    fn play_every_tune_for_three_agents() {
        for voice in 0..3 {
            for tune in [Tune::Finished, Tune::NeedsYou] {
                play(tune, voice, 0.8);
                std::thread::sleep(std::time::Duration::from_millis(400));
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

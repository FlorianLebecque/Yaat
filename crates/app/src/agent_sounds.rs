//! The short tunes an agent plays when it finishes or needs you. GPUI-free.
//!
//! The two tunes differ by shape: "finished" falls, "needs you" rises. Pitch
//! is left to tell the agents apart: each agent is a voice, moved by a few
//! semitones from the others.

/// Samples per second of every tune.
pub const SAMPLE_RATE: u32 = 44_100;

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

/// The tune's notes: semitones from A4 and length in seconds.
fn notes(tune: Tune) -> &'static [(i32, f32)] {
    match tune {
        // E5 then A4: a falling fourth, settled.
        Tune::Finished => &[(7, 0.12), (0, 0.32)],
        // A4, C♯5, E5: a rising arpeggio, asking.
        Tune::NeedsYou => &[(0, 0.09), (4, 0.09), (7, 0.28)],
    }
}

/// The frequency of a note `semitones` from A4 (440 Hz).
fn frequency(semitones: i32) -> f32 {
    440. * 2f32.powf(semitones as f32 / 12.)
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
    let shift = voice_offset(voice);
    let rate = SAMPLE_RATE as f32;
    let mut out = Vec::new();
    for &(note, length) in notes(tune) {
        let f = frequency(note + shift);
        let n = (length * rate) as usize;
        for i in 0..n {
            let t = i as f32 / rate;
            // A soft bell: a quick rise (no click), then an exponential decay
            // that reaches silence by the note's end.
            let attack = (t / 0.005).min(1.);
            let decay = (-5. * t / length).exp() * (1. - i as f32 / n as f32);
            let tone = (std::f32::consts::TAU * f * t).sin() + 0.25 * (std::f32::consts::TAU * 2. * f * t).sin();
            out.push(0.3 * attack * decay * tone);
        }
    }
    out
}

/// Plays `tune` as agent `voice` at `volume` (0..1), on a thread of its own
/// so the UI never waits on the sound device. No device: nothing plays.
// ponytail: opens the device per tune; keep one open on an audio thread if tunes get frequent.
pub fn play(tune: Tune, voice: usize, volume: f32) {
    let data: Vec<f32> = samples(tune, voice).into_iter().map(|x| x * volume.clamp(0., 1.)).collect();
    let length = std::time::Duration::from_secs_f32(data.len() as f32 / SAMPLE_RATE as f32);
    std::thread::spawn(move || {
        let mut sink = match rodio::DeviceSinkBuilder::open_default_sink() {
            Ok(sink) => sink,
            Err(e) => return eprintln!("agent sound: no audio output: {e}"),
        };
        sink.log_on_drop(false);
        let rate = std::num::NonZero::new(SAMPLE_RATE).unwrap();
        sink.mixer().add(rodio::buffer::SamplesBuffer::new(std::num::NonZero::<u16>::MIN, rate, data));
        // The device's buffer plays out after the last sample is handed over.
        std::thread::sleep(length + std::time::Duration::from_millis(250));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tunes_are_quiet_at_the_edges_and_agents_differ_in_pitch() {
        for tune in [Tune::Finished, Tune::NeedsYou] {
            let s = samples(tune, 0);
            assert!(!s.is_empty() && s.len() < SAMPLE_RATE as usize);
            assert!(s.iter().all(|x| x.abs() <= 1.));
            // No click: each tune starts and ends at silence.
            assert!(s[0].abs() < 1e-3 && s[s.len() - 1].abs() < 1e-3);
        }
        // Shapes: finished falls, needs you rises.
        let first_last = |t| (notes(t)[0].0, notes(t).last().unwrap().0);
        let (a, b) = first_last(Tune::Finished);
        assert!(a > b);
        let (a, b) = first_last(Tune::NeedsYou);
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
                std::thread::sleep(std::time::Duration::from_millis(700));
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

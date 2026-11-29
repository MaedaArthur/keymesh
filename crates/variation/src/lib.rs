//! Turns key events into strokes: how hard each press and release lands.
//!
//! Pure logic — no audio, no OS. Time is passed in as a `Duration` since an
//! arbitrary origin, so tests and the lab can feed synthetic timelines.

use std::collections::HashMap;
use std::time::Duration;

use rand::rngs::SmallRng;
use rand::{RngExt, SeedableRng};
use rand_distr::{Distribution, Normal};
use serde::{Deserialize, Serialize};

pub const MIN_INTENSITY: f32 = 0.6;
pub const MAX_INTENSITY: f32 = 1.4;

/// What kind of key this is, as far as the sound is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyClass {
    Generic,
    Space,
    Enter,
    Backspace,
    Modifier,
}

/// A physical key. `id` is the platform key code; it only needs to be stable
/// per key, since it seeds the key's fixed character.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key {
    pub id: u32,
    pub class: KeyClass,
    /// Where it sits across the keyboard: −100 left edge, 0 center, 100 right edge.
    pub x: i8,
}

impl Key {
    pub const fn new(id: u32, class: KeyClass) -> Key {
        Key { id, class, x: 0 }
    }

    pub const fn at(self, x: i8) -> Key {
        Key { x, ..self }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum KeyEvent {
    Pressed { key: Key, at: Duration },
    Released { key: Key, at: Duration },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrokeKind {
    Press,
    Release,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stroke {
    pub kind: StrokeKind,
    /// Press: 0.6..=1.4 centered on 1.0. Release: around 0.6 × its press.
    pub intensity: f32,
    /// Pitch factor, already including the key's character and jitter.
    pub pitch: f32,
    /// How much this stroke merges into the previous one of the same kind
    /// (any key): 1 = landed together, 0 = separate.
    pub fusion: f32,
    /// How partial the travel was, from tapping the same key fast: 0 = full.
    pub partial: f32,
}

/// Every knob of the model. Times are in milliseconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VariationConfig {
    pub space: f32,
    pub enter_backspace: f32,
    pub modifier: f32,

    pub pause_after_ms: f32,
    pub pause_full_ms: f32,
    pub pause_min: f32,
    pub pause_max: f32,

    pub burst_below_ms: f32,
    pub burst_full_ms: f32,
    pub burst_min: f32,
    pub burst_max: f32,

    pub drift_range: f32,
    pub drift_settle_ms: f32,
    pub tremor: f32,

    pub key_character: f32,
    pub pitch_jitter: f32,
    /// Smallest difference between two consecutive strokes of the same key.
    pub min_repeat_difference: f32,

    pub release_ratio: f32,
    pub release_held_after_ms: f32,
    pub release_held_full_ms: f32,
    pub release_held_max: f32,
    pub release_burst_max: f32,

    pub fusion_full_ms: f32,
    pub fusion_none_ms: f32,

    pub repeat_below_ms: f32,
    pub repeat_full_ms: f32,
    pub repeat_min: f32,
    pub repeat_max: f32,
}

impl Default for VariationConfig {
    fn default() -> Self {
        Self {
            space: 0.15,
            enter_backspace: 0.10,
            modifier: -0.10,

            pause_after_ms: 600.0,
            pause_full_ms: 2000.0,
            pause_min: 0.05,
            pause_max: 0.20,

            burst_below_ms: 120.0,
            burst_full_ms: 60.0,
            burst_min: 0.05,
            burst_max: 0.15,

            drift_range: 0.05,
            drift_settle_ms: 3000.0,
            tremor: 0.02,

            key_character: 0.01,
            pitch_jitter: 0.005,
            min_repeat_difference: 0.01,

            release_ratio: 0.6,
            release_held_after_ms: 300.0,
            release_held_full_ms: 1000.0,
            release_held_max: 0.10,
            release_burst_max: 0.10,

            fusion_full_ms: 10.0,
            fusion_none_ms: 30.0,

            repeat_below_ms: 150.0,
            repeat_full_ms: 80.0,
            repeat_min: 0.05,
            repeat_max: 0.15,
        }
    }
}

impl VariationConfig {
    /// A model with every layer switched off: the robotic baseline.
    pub fn flat() -> Self {
        Self {
            space: 0.0,
            enter_backspace: 0.0,
            modifier: 0.0,
            pause_min: 0.0,
            pause_max: 0.0,
            burst_min: 0.0,
            burst_max: 0.0,
            drift_range: 0.0,
            tremor: 0.0,
            key_character: 0.0,
            pitch_jitter: 0.0,
            min_repeat_difference: 0.0,
            release_held_max: 0.0,
            release_burst_max: 0.0,
            fusion_full_ms: 0.0,
            fusion_none_ms: 0.0,
            repeat_min: 0.0,
            repeat_max: 0.0,
            ..Self::default()
        }
    }
}

struct Held {
    at: Duration,
    intensity: f32,
    partial: f32,
}

struct LastPress {
    key: Key,
    at: Duration,
    intensity: f32,
    pitch: f32,
}

pub struct Variation {
    cfg: VariationConfig,
    rng: SmallRng,
    last_press: Option<LastPress>,
    /// Gap between the two most recent presses, in ms.
    last_gap_ms: Option<f32>,
    /// Smoothed gap between presses while typing continuously, in ms.
    avg_gap_ms: Option<f32>,
    drift: f32,
    drift_at: Option<Duration>,
    held: HashMap<u32, Held>,
    /// Last press time per key, for same-key repeats.
    pressed_at: HashMap<u32, Duration>,
    last_release_at: Option<Duration>,
}

impl Variation {
    pub fn new(cfg: VariationConfig, seed: u64) -> Self {
        Self {
            cfg,
            rng: SmallRng::seed_from_u64(seed),
            last_press: None,
            last_gap_ms: None,
            avg_gap_ms: None,
            drift: 0.0,
            drift_at: None,
            held: HashMap::new(),
            pressed_at: HashMap::new(),
            last_release_at: None,
        }
    }

    pub fn config(&self) -> &VariationConfig {
        &self.cfg
    }

    pub fn set_config(&mut self, cfg: VariationConfig) {
        self.cfg = cfg;
    }

    /// `None` for a release whose press we never saw.
    pub fn on_event(&mut self, event: KeyEvent) -> Option<Stroke> {
        match event {
            KeyEvent::Pressed { key, at } => Some(self.press(key, at)),
            KeyEvent::Released { key, at } => self.release(key, at),
        }
    }

    fn press(&mut self, key: Key, at: Duration) -> Stroke {
        let cfg = self.cfg.clone();
        let gap_ms = self
            .last_press
            .as_ref()
            .map(|p| at.saturating_sub(p.at).as_secs_f32() * 1000.0);
        self.update_speed(gap_ms);
        let fusion = self.fusion(gap_ms);
        let partial = self.partial(key, at);

        let repeat = if partial > 0.0 { lerp(cfg.repeat_min, cfg.repeat_max, partial) } else { 0.0 };
        let base = 1.0 + self.key_layer(key) + self.rhythm_layer(gap_ms) + self.advance_drift(at) - repeat;
        let character = key_character(key, cfg.key_character);

        let mut intensity = 0.0;
        let mut pitch = 0.0;
        for _ in 0..8 {
            intensity = (base + self.normal(cfg.tremor)).clamp(MIN_INTENSITY, MAX_INTENSITY);
            pitch = character * (1.0 + self.uniform(cfg.pitch_jitter));
            if !self.repeats_last(key, intensity, pitch) {
                break;
            }
        }
        if self.repeats_last(key, intensity, pitch) {
            // Redraws kept landing too close (e.g. clamped at a bound): step away.
            let last = self.last_press.as_ref().map_or(1.0, |p| p.intensity);
            let step = cfg.min_repeat_difference;
            intensity = if last + step <= MAX_INTENSITY { last + step } else { last - step };
        }

        self.last_press = Some(LastPress { key, at, intensity, pitch });
        self.held.insert(key.id, Held { at, intensity, partial });
        self.pressed_at.insert(key.id, at);
        Stroke { kind: StrokeKind::Press, intensity, pitch, fusion, partial }
    }

    fn release(&mut self, key: Key, at: Duration) -> Option<Stroke> {
        let held = self.held.remove(&key.id)?;
        let release_gap = self.last_release_at.map(|t| at.saturating_sub(t).as_secs_f32() * 1000.0);
        self.last_release_at = Some(at);
        let fusion = self.fusion(release_gap);
        let cfg = &self.cfg;
        let held_ms = at.saturating_sub(held.at).as_secs_f32() * 1000.0;

        let held_penalty = cfg.release_held_max
            * ramp(held_ms, cfg.release_held_after_ms, cfg.release_held_full_ms);
        let burst_penalty = match self.last_gap_ms {
            Some(gap) if gap < cfg.burst_below_ms => {
                cfg.release_burst_max * ramp(gap, cfg.burst_below_ms, cfg.burst_full_ms)
            }
            _ => 0.0,
        };

        let tremor = cfg.tremor;
        let ceiling = held.intensity * cfg.release_ratio + 0.1;
        let mut intensity = held.intensity * cfg.release_ratio - held_penalty - burst_penalty
            + self.normal(tremor);
        // A release is always weaker than its own press.
        intensity = intensity.clamp(0.2, ceiling.min(held.intensity - 0.05));

        let pitch = key_character(key, self.cfg.key_character)
            * (1.0 + self.uniform(self.cfg.pitch_jitter));
        Some(Stroke { kind: StrokeKind::Release, intensity, pitch, fusion, partial: held.partial })
    }

    fn key_layer(&self, key: Key) -> f32 {
        match key.class {
            KeyClass::Space => self.cfg.space,
            KeyClass::Enter | KeyClass::Backspace => self.cfg.enter_backspace,
            KeyClass::Modifier => self.cfg.modifier,
            KeyClass::Generic => 0.0,
        }
    }

    fn rhythm_layer(&self, gap_ms: Option<f32>) -> f32 {
        let cfg = &self.cfg;
        match gap_ms {
            // First key ever counts as coming out of the longest pause.
            None => cfg.pause_max,
            Some(gap) if gap > cfg.pause_after_ms => {
                lerp(cfg.pause_min, cfg.pause_max, ramp(gap, cfg.pause_after_ms, cfg.pause_full_ms))
            }
            Some(gap) if gap < cfg.burst_below_ms => {
                let speed = self.avg_gap_ms.unwrap_or(gap);
                -lerp(cfg.burst_min, cfg.burst_max, ramp(speed, cfg.burst_below_ms, cfg.burst_full_ms))
            }
            Some(_) => 0.0,
        }
    }

    /// 1 when strokes land together, fading to 0 by `fusion_none_ms`.
    fn fusion(&self, gap_ms: Option<f32>) -> f32 {
        let cfg = &self.cfg;
        match gap_ms {
            Some(gap) if cfg.fusion_none_ms > 0.0 => 1.0 - ramp(gap, cfg.fusion_full_ms, cfg.fusion_none_ms),
            _ => 0.0,
        }
    }

    /// How partial a same-key repeat is: 0 above `repeat_below_ms`, 1 at
    /// `repeat_full_ms` or faster.
    fn partial(&self, key: Key, at: Duration) -> f32 {
        let cfg = &self.cfg;
        match self.pressed_at.get(&key.id) {
            Some(&prev) if cfg.repeat_max > 0.0 => {
                let gap = at.saturating_sub(prev).as_secs_f32() * 1000.0;
                if gap < cfg.repeat_below_ms { ramp(gap, cfg.repeat_below_ms, cfg.repeat_full_ms).max(0.01) } else { 0.0 }
            }
            _ => 0.0,
        }
    }

    fn update_speed(&mut self, gap_ms: Option<f32>) {
        self.last_gap_ms = gap_ms;
        self.avg_gap_ms = match (gap_ms, self.avg_gap_ms) {
            (Some(gap), _) if gap > self.cfg.pause_after_ms => None,
            (Some(gap), Some(avg)) => Some(avg + 0.3 * (gap - avg)),
            (Some(gap), None) => Some(gap),
            (None, _) => None,
        };
    }

    /// Mean-reverting random walk over time (Ornstein–Uhlenbeck), exact for
    /// any step size, so it keeps moving across pauses without jumping.
    fn advance_drift(&mut self, at: Duration) -> f32 {
        let range = self.cfg.drift_range;
        if range <= 0.0 {
            self.drift = 0.0;
            self.drift_at = Some(at);
            return 0.0;
        }
        let sigma = range / 2.0;
        let tau = self.cfg.drift_settle_ms.max(1.0) / 1000.0;
        let dt = self.drift_at.map_or(f32::INFINITY, |t| at.saturating_sub(t).as_secs_f32());
        let decay = (-dt / tau).exp();
        let spread = sigma * (1.0 - decay * decay).sqrt();
        self.drift = (self.drift * decay + self.normal(spread)).clamp(-range, range);
        self.drift_at = Some(at);
        self.drift
    }

    fn repeats_last(&self, key: Key, intensity: f32, pitch: f32) -> bool {
        let min = self.cfg.min_repeat_difference;
        match &self.last_press {
            Some(last) if last.key == key && min > 0.0 => {
                (intensity - last.intensity).abs() < min && (pitch - last.pitch).abs() < min / 10.0
            }
            _ => false,
        }
    }

    fn normal(&mut self, std_dev: f32) -> f32 {
        if std_dev <= 0.0 {
            return 0.0;
        }
        Normal::new(0.0, std_dev).map_or(0.0, |n| n.sample(&mut self.rng))
    }

    fn uniform(&mut self, half_width: f32) -> f32 {
        if half_width <= 0.0 {
            return 0.0;
        }
        self.rng.random_range(-half_width..=half_width)
    }
}

/// Fixed pitch offset per key, the same on every launch.
fn key_character(key: Key, amount: f32) -> f32 {
    let mut x = u64::from(key.id).wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    let unit = (x >> 11) as f32 / (1u64 << 53) as f32; // 0..1
    1.0 + amount * (unit * 2.0 - 1.0)
}

/// 0 at `from`, 1 at `to`, clamped. Works in either direction.
fn ramp(x: f32, from: f32, to: f32) -> f32 {
    if (to - from).abs() < f32::EPSILON {
        return 1.0;
    }
    ((x - from) / (to - from)).clamp(0.0, 1.0)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[cfg(test)]
mod tests {
    use super::*;

    const LETTER: Key = Key::new(0, KeyClass::Generic);
    const SPACE: Key = Key::new(49, KeyClass::Space);

    fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }

    fn model(seed: u64) -> Variation {
        Variation::new(VariationConfig::default(), seed)
    }

    /// Presses `keys` one after another, `gap` ms apart, each held 80 ms.
    fn type_keys(v: &mut Variation, keys: &[Key], start: u64, gap: u64) -> Vec<Stroke> {
        let mut out = Vec::new();
        for (i, &key) in keys.iter().enumerate() {
            let t = start + i as u64 * gap;
            out.push(v.on_event(KeyEvent::Pressed { key, at: ms(t) }).unwrap());
            out.push(v.on_event(KeyEvent::Released { key, at: ms(t + 80) }).unwrap());
        }
        out
    }

    fn presses(strokes: &[Stroke]) -> impl Iterator<Item = &Stroke> {
        strokes.iter().filter(|s| s.kind == StrokeKind::Press)
    }

    fn mean(xs: impl Iterator<Item = f32>) -> f32 {
        let v: Vec<f32> = xs.collect();
        v.iter().sum::<f32>() / v.len() as f32
    }

    #[test]
    fn space_is_stronger_than_a_letter_on_average() {
        let mut v = model(1);
        let keys: Vec<Key> = (0..400).map(|i| if i % 2 == 0 { LETTER } else { SPACE }).collect();
        let strokes = type_keys(&mut v, &keys, 0, 200);
        let p: Vec<&Stroke> = presses(&strokes).collect();
        let letters = mean(p.iter().step_by(2).map(|s| s.intensity));
        let spaces = mean(p.iter().skip(1).step_by(2).map(|s| s.intensity));
        assert!(spaces > letters + 0.1, "space {spaces} vs letter {letters}");
    }

    #[test]
    fn first_stroke_after_a_pause_beats_one_inside_a_burst() {
        let mut after_pause = Vec::new();
        let mut in_burst = Vec::new();
        for seed in 0..200 {
            let mut v = model(seed);
            let burst = type_keys(&mut v, &[LETTER; 10], 0, 70);
            in_burst.push(presses(&burst).last().unwrap().intensity);
            let next = type_keys(&mut v, &[LETTER], 10 * 70 + 1500, 0);
            after_pause.push(next[0].intensity);
        }
        let pause = mean(after_pause.into_iter());
        let burst = mean(in_burst.into_iter());
        assert!(pause > burst + 0.15, "after pause {pause} vs burst {burst}");
    }

    #[test]
    fn intensity_stays_in_range() {
        // Exaggerated tremor so the clamp is exercised.
        let cfg = VariationConfig { tremor: 0.5, ..Default::default() };
        let mut v = Variation::new(cfg, 7);
        let keys: Vec<Key> = (0..500).map(|i| Key::new(i % 40, KeyClass::Space)).collect();
        for s in presses(&type_keys(&mut v, &keys, 0, 90)) {
            assert!((MIN_INTENSITY..=MAX_INTENSITY).contains(&s.intensity), "{}", s.intensity);
        }
    }

    #[test]
    fn same_key_twice_never_sounds_identical() {
        for seed in 0..50 {
            // Near-zero randomness makes collisions likely.
            let cfg = VariationConfig { tremor: 0.0001, pitch_jitter: 0.0, ..Default::default() };
            let mut v = Variation::new(cfg.clone(), seed);
            let strokes = type_keys(&mut v, &[LETTER; 100], 0, 150);
            let p: Vec<&Stroke> = presses(&strokes).collect();
            for w in p.windows(2) {
                let d = (w[0].intensity - w[1].intensity).abs();
                assert!(d >= cfg.min_repeat_difference - 1e-6, "seed {seed}: diff {d}");
            }
        }
    }

    #[test]
    fn drift_is_continuous() {
        let mut v = model(3);
        let mut prev = v.advance_drift(ms(0));
        for i in 1..2000 {
            let d = v.advance_drift(ms(i * 10));
            assert!((d - prev).abs() < 0.02, "jump of {} at step {i}", d - prev);
            assert!(d.abs() <= VariationConfig::default().drift_range);
            prev = d;
        }
    }

    #[test]
    fn release_is_weaker_than_its_press() {
        let mut v = model(5);
        let keys: Vec<Key> = (0..300).map(|i| Key::new(i % 30, KeyClass::Generic)).collect();
        let strokes = type_keys(&mut v, &keys, 0, 110);
        for pair in strokes.chunks(2) {
            assert_eq!(pair[1].kind, StrokeKind::Release);
            assert!(pair[1].intensity < pair[0].intensity);
        }
    }

    #[test]
    fn long_hold_softens_the_release() {
        let mut short = Vec::new();
        let mut long = Vec::new();
        for seed in 0..200 {
            let mut v = model(seed);
            v.on_event(KeyEvent::Pressed { key: LETTER, at: ms(0) });
            short.push(v.on_event(KeyEvent::Released { key: LETTER, at: ms(80) }).unwrap().intensity);
            let mut v = model(seed);
            v.on_event(KeyEvent::Pressed { key: LETTER, at: ms(0) });
            long.push(v.on_event(KeyEvent::Released { key: LETTER, at: ms(1500) }).unwrap().intensity);
        }
        assert!(mean(short.into_iter()) > mean(long.into_iter()) + 0.07);
    }

    #[test]
    fn release_without_a_press_is_ignored() {
        let mut v = model(0);
        assert!(v.on_event(KeyEvent::Released { key: LETTER, at: ms(5) }).is_none());
    }

    #[test]
    fn key_character_is_fixed_per_key() {
        let a = key_character(Key::new(12, KeyClass::Generic), 0.01);
        let b = key_character(Key::new(12, KeyClass::Generic), 0.01);
        let c = key_character(Key::new(13, KeyClass::Generic), 0.01);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!((0.99..=1.01).contains(&a));
    }

    #[test]
    fn same_seed_same_strokes() {
        let keys = [LETTER, SPACE, LETTER, LETTER];
        let a = type_keys(&mut model(42), &keys, 0, 130);
        let b = type_keys(&mut model(42), &keys, 0, 130);
        assert_eq!(a, b);
    }

    #[test]
    fn fusion_follows_the_gap_to_the_previous_stroke() {
        let other = Key::new(1, KeyClass::Generic);
        let fusion_at = |gap: u64| {
            let mut v = model(0);
            v.on_event(KeyEvent::Pressed { key: LETTER, at: ms(1000) });
            v.on_event(KeyEvent::Pressed { key: other, at: ms(1000 + gap) }).unwrap().fusion
        };
        assert_eq!(fusion_at(5), 1.0);
        assert_eq!(fusion_at(10), 1.0);
        assert!((fusion_at(20) - 0.5).abs() < 1e-6);
        assert_eq!(fusion_at(30), 0.0);
        assert_eq!(fusion_at(200), 0.0);
        assert_eq!(model(0).on_event(KeyEvent::Pressed { key: LETTER, at: ms(0) }).unwrap().fusion, 0.0);
    }

    #[test]
    fn releases_fuse_with_releases() {
        let mut v = model(0);
        let other = Key::new(1, KeyClass::Generic);
        v.on_event(KeyEvent::Pressed { key: LETTER, at: ms(0) });
        v.on_event(KeyEvent::Pressed { key: other, at: ms(100) });
        v.on_event(KeyEvent::Released { key: LETTER, at: ms(300) });
        let r = v.on_event(KeyEvent::Released { key: other, at: ms(304) }).unwrap();
        assert_eq!(r.fusion, 1.0);
    }

    #[test]
    fn fast_same_key_taps_are_partial_and_softer() {
        let other = Key::new(1, KeyClass::Generic);
        let mut same = Vec::new();
        let mut alternating = Vec::new();
        for seed in 0..100 {
            let s = type_keys(&mut model(seed), &[LETTER; 12], 0, 95);
            let a = type_keys(&mut model(seed), &[LETTER, other].repeat(6), 0, 95);
            same.extend(presses(&s).skip(2).map(|x| (x.intensity, x.partial)));
            alternating.extend(presses(&a).skip(2).map(|x| (x.intensity, x.partial)));
        }
        assert!(same.iter().all(|&(_, p)| p > 0.5));
        assert!(alternating.iter().all(|&(_, p)| p == 0.0));
        let soft = mean(same.iter().map(|x| x.0));
        let full = mean(alternating.iter().map(|x| x.0));
        assert!(full > soft + 0.08, "same key {soft} vs alternating {full}");
    }

    #[test]
    fn flat_model_is_constant() {
        let mut v = Variation::new(VariationConfig::flat(), 9);
        let keys: Vec<Key> = (0..50).map(|i| if i % 3 == 0 { SPACE } else { LETTER }).collect();
        for s in presses(&type_keys(&mut v, &keys, 0, 90)) {
            assert_eq!(s.intensity, 1.0);
            assert_eq!(s.pitch, 1.0);
            assert_eq!(s.fusion, 0.0);
            assert_eq!(s.partial, 0.0);
        }
    }
}

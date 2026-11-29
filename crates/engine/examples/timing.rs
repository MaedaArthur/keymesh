//! Measures key-to-sound timing on the real output, with no keyboard: fires
//! strokes at uneven moments (at volume 0) and prints how steady the delay was
//! inside keymesh, against starting each voice at the next buffer.
//!
//!     cargo run --release -p keymesh-engine --example timing

use std::sync::Arc;
use std::thread;
use std::time::Duration;

use keymesh_engine::{Engine, Status};
use keymesh_sound::{SamplePack, SoundSource, ToneConfig};
use keymesh_variation::{Key, KeyClass, Stroke, StrokeKind};

fn main() {
    let pack_dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../packs/cream");
    let mut pack = SamplePack::from_dir(std::path::Path::new(pack_dir), ToneConfig::default(), 0).expect("cream pack");
    let engine = Engine::start(Arc::clone(&pack.bank()), 0.0);
    while !matches!(engine.status(), Status::Running { .. }) {
        thread::sleep(Duration::from_millis(50));
    }
    println!("output: {:?}", engine.status());
    thread::sleep(Duration::from_millis(300));

    let stroke = Stroke { kind: StrokeKind::Press, intensity: 1.0, pitch: 1.0, fusion: 0.0, partial: 0.0 };
    let mut seed = 0x9e37_79b9u32;
    for _ in 0..200 {
        engine.play(pack.voice(Key::new(0, KeyClass::Generic), &stroke));
        // Uneven gaps, 15–90 ms, like typing.
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        thread::sleep(Duration::from_micros(15_000 + (seed % 75_000) as u64));
    }
    thread::sleep(Duration::from_millis(200));
    let t = engine.take_timing().expect("strokes played");
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    println!(
        "{} strokes: scheduled {:.3}–{:.3} ms (spread {:.3} ms) · unscheduled {:.3}–{:.3} ms (spread {:.3} ms) · {} late",
        t.strokes,
        ms(t.min),
        ms(t.max),
        ms(t.max) - ms(t.min),
        ms(t.unscheduled_min),
        ms(t.unscheduled_max),
        ms(t.unscheduled_max) - ms(t.unscheduled_min),
        t.late
    );
    if let Some(device) = engine.output_latency() {
        println!("the device adds {:.1} ms on top, the same for every stroke", ms(device));
    }
}

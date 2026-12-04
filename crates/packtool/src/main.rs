//! keymesh-pack: import, re-voice and measure sound packs.

use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};
use keymesh_packtool::{analyze, import, slice, voice};

#[derive(Parser)]
#[command(about = "Build and measure keymesh sound packs")]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Import a Mechvibes v2 pack (config.json + one audio sprite) as a keymesh pack.
    ImportMechvibes {
        /// Mechvibes pack folder.
        pack_dir: PathBuf,
        /// Output pack folder.
        out_dir: PathBuf,
        #[arg(long)]
        name: String,
    },
    /// Build a pack from recordings of single keystrokes (one file per key, or
    /// isolated presses with quiet between them).
    Slice {
        /// Output pack folder.
        out_dir: PathBuf,
        /// Letter-key recordings.
        #[arg(required = true)]
        letters: Vec<PathBuf>,
        #[arg(long)]
        name: String,
        #[arg(long, default_value = "")]
        description: String,
        #[arg(long, num_args = 1..)]
        space: Vec<PathBuf>,
        #[arg(long, num_args = 1..)]
        enter: Vec<PathBuf>,
        #[arg(long, num_args = 1..)]
        backspace: Vec<PathBuf>,
        #[arg(long, num_args = 1..)]
        modifier: Vec<PathBuf>,
        /// Quiet (ms) that separates two strokes.
        #[arg(long, default_value_t = 200)]
        gap_ms: usize,
        /// High-pass the recordings at this frequency (Hz) to drop rumble; 0 = off.
        #[arg(long, default_value_t = 0.0)]
        highpass: f64,
    },
    /// Soften a pack's highs with a gentle sloped cut, and set its level.
    Soften {
        base_pack: PathBuf,
        /// Output pack folder (replaced if it exists).
        out_dir: PathBuf,
        #[arg(long)]
        name: String,
        #[arg(long, default_value = "")]
        description: String,
        /// Where the cut starts (Hz); it reaches full depth two octaves up.
        #[arg(long, default_value_t = 2500.0)]
        from_hz: f64,
        /// How much quieter the highs get, in dB.
        #[arg(long, default_value_t = 6.0)]
        cut_db: f64,
        /// Add a broad bump of --body-db around this frequency (Hz).
        #[arg(long, default_value_t = 450.0)]
        body_hz: f64,
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        body_db: f64,
        /// Add a little room: a diffuse tail falling 60 dB over this many ms (0 = none).
        #[arg(long, default_value_t = 0.0)]
        room_ms: f64,
        /// How loud the room tail is against the dry sound, in dB.
        #[arg(long, default_value_t = -12.0, allow_hyphen_values = true)]
        room_db: f64,
        /// The pack's level_db (character on top of the shared loudness).
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        level_db: f64,
    },
    /// Shorten a pack's tails and lift its releases, and set its level.
    Tighten {
        base_pack: PathBuf,
        /// Output pack folder (replaced if it exists).
        out_dir: PathBuf,
        #[arg(long)]
        name: String,
        #[arg(long, default_value = "")]
        description: String,
        /// Time after each take's peak left as recorded (ms).
        #[arg(long, default_value_t = 3.0)]
        hold_ms: f64,
        /// Then the tail falls 60 dB over this many ms.
        #[arg(long, default_value_t = 40.0)]
        fall_ms: f64,
        /// Gain on the release takes, in dB.
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        release_db: f64,
        /// The pack's level_db (character on top of the shared loudness).
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        level_db: f64,
    },
    /// Re-voice a pack toward reference audio of another switch (EQ only).
    MatchVoice {
        /// Pack folder to start from.
        base_pack: PathBuf,
        /// Output pack folder (replaced if it exists).
        out_dir: PathBuf,
        /// Reference audio of the target switch (sound tests, any common format).
        #[arg(required = true)]
        refs: Vec<PathBuf>,
        #[arg(long)]
        name: String,
        #[arg(long, default_value = "")]
        description: String,
        /// Largest boost or cut per band, in dB.
        #[arg(long, default_value_t = 6.0)]
        max_db: f64,
    },
    /// Print sound descriptors (centroid, low/high share, decay, release level) per pack.
    Describe {
        #[arg(required = true)]
        pack_dir: Vec<PathBuf>,
    },
    /// Print the HF ring and peakiness of the tails in rendered WAVs.
    Tail {
        #[arg(required = true)]
        wav: Vec<PathBuf>,
    },
}

fn main() -> Result<()> {
    match Args::parse().command {
        Command::ImportMechvibes { pack_dir, out_dir, name } => import::import(&pack_dir, &out_dir, &name),
        Command::Slice { out_dir, letters, name, description, space, enter, backspace, modifier, gap_ms, highpass } => {
            let sources = slice::Sources { generic: letters, space, enter, backspace, modifier };
            slice::slice(&sources, &out_dir, &name, &description, gap_ms, highpass)
        }
        Command::Soften { base_pack, out_dir, name, description, from_hz, cut_db, body_hz, body_db, room_ms, room_db, level_db } => {
            let how = voice::Softening { from_hz, cut_db, body_hz, body_db, room_ms, room_db, level_db };
            voice::soften(&base_pack, &out_dir, &name, &description, &how).map(|_| ())
        }
        Command::Tighten { base_pack, out_dir, name, description, hold_ms, fall_ms, release_db, level_db } => {
            let how = voice::Tightening { hold_ms, fall_ms, release_db, level_db };
            voice::tighten(&base_pack, &out_dir, &name, &description, &how)
        }
        Command::MatchVoice { base_pack, out_dir, refs, name, description, max_db } => {
            voice::match_voice(&base_pack, &out_dir, &refs, &name, &description, max_db).map(|_| ())
        }
        Command::Describe { pack_dir } => {
            for dir in pack_dir {
                println!("{}", analyze::describe(&dir)?.line());
            }
            Ok(())
        }
        Command::Tail { wav } => {
            for path in wav {
                let m = analyze::tail(&path)?;
                println!("{:50} HF ring {:6.1} dB   peakiness {:5.1} dB", path.display(), m.ring_db, m.peakiness_db);
            }
            Ok(())
        }
    }
}

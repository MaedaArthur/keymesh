//! keymesh-pack: import, re-voice and measure sound packs.

use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};
use keymesh_packtool::{analyze, import, voice};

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

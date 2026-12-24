//! Damaged and hostile files. Nothing may crash the tool, and nothing may pass that was not proven.
//!
//! `SNITCH_ROUNDS=4000 cargo test --release --test damage` looks longer. At 60000 rounds, which is
//! about a million files, one is known to pass with the name in it: a GIF whose colour table was
//! made longer, so that the words of a comment became colours. Nothing in such a file is wrong.

mod common;

use common::{CLEANABLE, sample};
use snitch::clean::{Options, clean};
use snitch::look::look;
use snitch::strip::prove;

/// A small, fixed random source, so a failure can be repeated.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % below.max(1) as u64) as usize
    }
}

/// Damage a file the way broken disks, bad programs and hostile people do. The answer says whether
/// a piece of the file was copied to another place.
fn damage(data: &mut Vec<u8>, dice: &mut Dice) -> bool {
    let mut copied = false;
    for _ in 0..=dice.roll(4) {
        if data.len() < 8 {
            return copied;
        }
        let at = dice.roll(data.len());
        match dice.roll(8) {
            0 => data.truncate(at),
            1 => data[at] ^= 1 << dice.roll(8),
            2 => data[at] = dice.roll(256) as u8,
            // Lengths and counts are what a reader trusts, so they get the worst values.
            3 | 4 => {
                let worst: [&[u8]; 6] = [
                    &[0xFF; 4],
                    &[0x7F, 0xFF, 0xFF, 0xFF],
                    &[0xFF, 0xFF, 0xFF, 0x7F],
                    &[0; 4],
                    &[0, 0, 0, 1],
                    &[0xFF; 8],
                ];
                let v = worst[dice.roll(worst.len())];
                let end = (at + v.len()).min(data.len());
                data[at..end].copy_from_slice(&v[..end - at]);
            }
            5 => {
                let end = (at + dice.roll(64)).min(data.len());
                data.drain(at..end);
            }
            6 => {
                let end = (at + dice.roll(200)).min(data.len());
                let part = data[at..end].to_vec();
                let to = dice.roll(data.len());
                data.splice(to..to, part);
                copied = true;
            }
            _ => {
                let end = (at + dice.roll(200)).min(data.len());
                let part = data[at..end].to_vec();
                data.extend(part);
                copied = true;
            }
        }
    }
    copied
}

#[test]
fn damaged_files_never_crash_it_and_never_pass_unproven() {
    let rounds: usize = std::env::var("SNITCH_ROUNDS")
        .ok()
        .and_then(|r| r.parse().ok())
        .unwrap_or(150);
    let quiet = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let mut trouble = Vec::new();
    for name in CLEANABLE.into_iter().chain(["letter.pdf"]) {
        let source = sample(name);
        for round in 0..rounds {
            let mut data = source.clone();
            let mut dice = Dice(0x9E37_79B9_7F4A_7C15 ^ ((round as u64 + 1) * 0x1_0000_01B3));
            let copied = damage(&mut data, &mut dice);
            let result = std::panic::catch_unwind(|| {
                let before = look(&data);
                let Ok(out) = clean(data.clone(), &Options::default()) else {
                    return Ok(());
                };
                let after = look(&out);
                if prove(&before, &after, &Options::default()).is_err() {
                    return Ok(());
                }
                for word in ["Sample Person", "SN-TEST-0001", "48.8584", "+48.8584"] {
                    // Text that was pasted into the compressed picture itself can stay there, and
                    // the README says so. In a JPEG or GIF it has to pass for a piece of the
                    // picture, in the other formats it is not noticed.
                    if !copied && out.windows(word.len()).any(|w| w == word.as_bytes()) {
                        return Err(format!("passed, and still says {word}"));
                    }
                }
                match clean(out.clone(), &Options::default()) {
                    Ok(again) if again == out => Ok(()),
                    Ok(_) => Err("cleaning twice changed something".to_string()),
                    Err(e) => Err(format!("refused its own output: {e}")),
                }
            });
            match result {
                Ok(Ok(())) => {}
                Ok(Err(e)) => trouble.push(format!("{name} round {round}: {e}")),
                Err(p) => {
                    let text = p
                        .downcast_ref::<String>()
                        .cloned()
                        .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                        .unwrap_or_default();
                    trouble.push(format!("{name} round {round}: PANIC {text}"));
                }
            }
        }
    }
    std::panic::set_hook(quiet);
    assert!(
        trouble.is_empty(),
        "{} of them:\n{}",
        trouble.len(),
        trouble[..trouble.len().min(20)].join("\n")
    );
}

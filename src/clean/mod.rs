//! Taking the private data out without touching the picture.
//!
//! NOTHING IS RE-ENCODED. Each format has its own surgery: parts that carry the picture are copied
//! as they are, parts that decide how it looks are kept, and the rest is left behind. A file whose
//! structure does not add up is refused, because a guess is how a photo gets broken or a block of
//! metadata gets missed.
//!
//! What this module says it did counts for nothing. The answer a person sees comes from `look`,
//! which reads the finished file with code of its own.

use crate::kind::{Kind, Sniffed, sniff};

mod bmff;
mod display;
mod gif;
mod heif;
mod icc;
mod jpeg;
mod png;
mod svg;
mod tiff;
mod webp;

#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    /// Take the colour profile out too. Colours can shift on a good screen.
    pub drop_profile: bool,
    /// Keep the main picture only: no HDR layer, no second view, no further pages.
    pub single: bool,
    /// Put a bare "made with AI" label back when the file said so.
    pub keep_ai_label: bool,
}

/// Clean a file held in memory. The buffer is taken over, so a large video is edited in place.
pub fn clean(data: Vec<u8>, options: &Options) -> Result<Vec<u8>, String> {
    clean_at(data, options, 0)
}

fn clean_at(data: Vec<u8>, options: &Options, depth: u8) -> Result<Vec<u8>, String> {
    match sniff(&data) {
        Sniffed::Known(Kind::Jpeg) => jpeg::clean(&data, options),
        Sniffed::Known(Kind::Png) => png::clean(&data, options),
        Sniffed::Known(Kind::Webp) => webp::clean(&data, options),
        Sniffed::Known(Kind::Gif) => gif::clean(&data, options),
        Sniffed::Known(Kind::Tiff) => tiff::clean(&data, options),
        Sniffed::Known(Kind::Heic | Kind::Avif) => bmff::clean(data, true, options),
        Sniffed::Known(Kind::Video) => bmff::clean(data, false, options),
        Sniffed::Known(Kind::Svg) if depth < 3 => svg::clean(&data, options, depth),
        Sniffed::Known(Kind::Svg) => Err("drawings inside drawings, too deep to follow".into()),
        Sniffed::Known(Kind::Pdf) => Err("SNITCH reads PDF files and cannot clean them".into()),
        Sniffed::NotHandled(name) => Err(format!("this is {name}, which SNITCH cannot clean")),
        Sniffed::Unknown => Err("not a picture format SNITCH knows".into()),
    }
}

/// Does picture data that stays lie on top of something that goes? In a sound file it never does.
/// In a damaged one the "picture" can turn out to be the metadata itself.
fn overlap(kept: &mut [(usize, usize)], gone: &mut [(usize, usize)]) -> bool {
    kept.sort_unstable();
    gone.sort_unstable();
    let mut rest = gone.iter().filter(|g| g.1 > g.0).peekable();
    let mut reach = 0;
    for k in kept.iter().filter(|k| k.1 > k.0) {
        // Everything that starts before this part ends, against the furthest end so far.
        while let Some(g) = rest.next_if(|g| g.0 < k.1) {
            if g.1 > k.0 || g.0 < reach {
                return true;
            }
        }
        reach = reach.max(k.1);
    }
    rest.any(|g| g.0 < reach)
}

const OVERLAP: &str = "the picture data lies on top of other parts of the file";

#[cfg(test)]
mod tests {
    use super::overlap;

    #[test]
    fn parts_on_top_of_each_other_are_noticed() {
        let on = |kept: &[(usize, usize)], gone: &[(usize, usize)]| {
            overlap(&mut kept.to_vec(), &mut gone.to_vec())
        };
        assert!(!on(&[(10, 20), (30, 40)], &[(0, 10), (20, 30), (40, 50)]));
        assert!(on(&[(10, 20)], &[(19, 25)]));
        assert!(on(&[(10, 20)], &[(5, 11)]));
        assert!(on(&[(10, 20)], &[(0, 90)]));
        assert!(on(&[(10, 60), (12, 14)], &[(50, 55)]));
        assert!(!on(&[(10, 20)], &[(15, 15)]));
    }
}

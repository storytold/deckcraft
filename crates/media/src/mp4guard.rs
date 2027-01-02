//! Checks an MP4's box tree before symphonia reads it. Symphonia's MP4 reader reserves memory
//! from the entry counts in the sample tables (and reads each sample whole at its sample size,
//! from `stsz` or, in a fragmented file, from `trun` entries and the `tfhd` / `trex` defaults)
//! without checking them against the file, so a damaged count asks for gigabytes and the process
//! aborts — an allocation failure cannot be caught. A file passes when every box fits inside its
//! parent, every table's and run's entries fit inside its box, every sample fits inside the
//! file, the fragment runs together claim no more samples than the file has bytes, and the
//! cross-fragment run and empty-fragment rescan work stays bounded by the file length.

/// Boxes whose payload is a sequence of boxes.
const CONTAINERS: [&[u8; 4]; 11] = [b"moov", b"trak", b"mdia", b"minf", b"stbl", b"edts", b"dinf", b"udta", b"mvex", b"moof", b"traf"];

/// Maximum `samples * (max_runs + empty_runs + empty_trafs + empty_moofs)` work allowed, as a
/// multiple of the file length. Symphonia retains parsed `moof` segments and walks
/// `segs[cur_seg..]` for every track on every packet; an inactive track without samples never
/// advances `cur_seg`, so its empty runs, run-less `traf`s, and `traf`-less `moof`s are rescanned
/// for every packet of every other track. Separate single-run `moof`s keep `max_runs = 1`; a
/// multiplier of 16 admits realistic multi-run fragments (such as 8 kHz 8-bit mono with eight
/// 1000-sample runs per 1 s `moof`) while still bounding quadratic run floods linearly.
const MAX_RUN_WORK_PER_BYTE: u64 = 16;

/// Tighter multiplier for cross-segment empty items (`empty_runs + empty_trafs + empty_moofs`)
/// multiplied by total `samples`, since zero-sample structures add no media bytes of their own.
const MAX_EMPTY_WORK_PER_BYTE: u64 = 4;

/// Running fragment bounds tracked across a box-tree walk.
#[derive(Default)]
struct FragmentBudget {
    /// Total samples claimed by all `trun` boxes seen so far.
    samples: u64,
    /// Runs seen inside the current `moof`.
    moof_runs: u64,
    /// Most runs seen in any single `moof`.
    max_runs: u64,
    /// Runs that claim zero samples, over the whole file.
    empty_runs: u64,
    /// `traf` boxes containing no `trun` box, over the whole file.
    empty_trafs: u64,
    /// `moof` boxes containing no `traf` box, over the whole file.
    empty_moofs: u64,
    /// Whether the current `moof` contained a `traf` box.
    moof_has_traf: bool,
    /// Whether the current `traf` contained a `trun` box.
    traf_has_trun: bool,
}

impl FragmentBudget {
    fn within_limit(&self, file_len: u64) -> bool {
        let empty = self.empty_runs.saturating_add(self.empty_trafs).saturating_add(self.empty_moofs);
        let walked = self.max_runs.saturating_add(empty);
        self.samples.saturating_mul(walked) <= file_len.saturating_mul(MAX_RUN_WORK_PER_BYTE)
            && self.samples.saturating_mul(empty) <= file_len.saturating_mul(MAX_EMPTY_WORK_PER_BYTE)
    }
}

/// Whether symphonia can be given `b` (an MP4) without a damaged size reaching an allocation.
pub(crate) fn tables_fit(b: &[u8]) -> bool {
    boxes_fit(b, b.len() as u64, 0, &mut FragmentBudget::default())
}

/// Bytes symphonia's probe scans for a format marker before giving up.
const PROBE_SEARCH_LIMIT: usize = 1024 * 1024;

/// Whether symphonia can be given `b`, whatever the sniffer made of it: its probe takes the first
/// `ftyp` within its search window as the start of an MP4 (the size field 4 bytes before it), so
/// the table check must start where that parser will, not at offset 0.
pub(crate) fn probe_fits(b: &[u8]) -> bool {
    if crate::Container::sniff(b) == crate::Container::Mp4 && !tables_fit(b) {
        return false;
    }
    // The probe reads leading ID3v2 tags as metadata and searches again after the last one.
    let mut rest = b;
    while rest.starts_with(b"ID3") {
        let size = rest.get(6..10).map(|s| s.iter().fold(0usize, |a, &x| (a << 7) | (x & 0x7f) as usize)).unwrap_or(0);
        rest = rest.get(10 + size..).unwrap_or(&[]);
    }
    let head = &rest[..rest.len().min(PROBE_SEARCH_LIMIT + 16)];
    match head.windows(4).position(|w| w == b"ftyp") {
        Some(p) => tables_fit(&rest[p.saturating_sub(4)..]),
        None => true,
    }
}

/// The check every path into symphonia's demuxer runs first: `Corrupt` when symphonia would read
/// `b` (sniffed as `c`) as an MP4 whose tables do not fit the file. Other known containers skip
/// it (a WAV's audio bytes can spell an `ftyp`, but symphonia opens it as a WAV).
pub(crate) fn check(c: crate::Container, b: &[u8]) -> crate::Result<()> {
    use crate::Container;
    if matches!(c, Container::Mp4 | Container::Unknown | Container::Mp3) && !probe_fits(b) {
        return Err(crate::MediaError::Corrupt("the MP4's sample tables do not fit the file".into()));
    }
    Ok(())
}

use craft_media::isobmff::boxes::BoxIter;

fn be32(b: &[u8], at: usize) -> Option<u64> {
    b.get(at..at.checked_add(4)?).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]) as u64)
}

/// `budget` tracks claimed fragment samples and cross-fragment run/empty-segment rescan work.
fn boxes_fit(b: &[u8], file_len: u64, depth: u32, budget: &mut FragmentBudget) -> bool {
    if depth > 16 {
        return false;
    }
    let mut iter = if depth == 0 { BoxIter::new(b).allow_truncated() } else { BoxIter::new(b) };
    while let Some(item) = iter.next() {
        // Fewer than 8 trailing bytes are not a box header; symphonia stops there.
        let Ok(bx) = item else { return b.len().saturating_sub(iter.offset()) < 8 };
        let kind = &bx.kind.0;
        if bx.truncated {
            // A box that runs past the end of the file is fine at the top level (the file was cut
            // short; symphonia stops there), but never inside a parent (the iterator rejects it there) or for `moov` / `moof`.
            return !matches!(kind, b"moov" | b"moof");
        }
        let ok = if kind == b"moof" {
            moof_fits(bx.payload, file_len, depth + 1, budget)
        } else if kind == b"traf" {
            traf_fits(bx.payload, file_len, depth + 1, budget)
        } else if CONTAINERS.contains(&kind) {
            boxes_fit(bx.payload, file_len, depth + 1, budget)
        } else if kind == b"meta" {
            // ISO `meta` is a full box (4 bytes of version and flags first); QuickTime's is not.
            let skip = if be32(bx.payload, 0) == Some(0) { 4 } else { 0 };
            boxes_fit(&bx.payload[skip.min(bx.payload.len())..], file_len, depth + 1, budget)
        } else {
            table_fits(kind, bx.payload, file_len, budget)
        };
        if !ok {
            return false;
        }
    }
    true
}

fn moof_fits(payload: &[u8], file_len: u64, depth: u32, budget: &mut FragmentBudget) -> bool {
    let prev = (budget.moof_runs, budget.moof_has_traf);
    budget.moof_runs = 0;
    budget.moof_has_traf = false;
    let inner = boxes_fit(payload, file_len, depth, budget);
    let has_traf = budget.moof_has_traf;
    (budget.moof_runs, budget.moof_has_traf) = prev;
    if !inner {
        return false;
    }
    if !has_traf {
        budget.empty_moofs = budget.empty_moofs.saturating_add(1);
        return budget.within_limit(file_len);
    }
    true
}

fn traf_fits(payload: &[u8], file_len: u64, depth: u32, budget: &mut FragmentBudget) -> bool {
    budget.moof_has_traf = true;
    let prev = budget.traf_has_trun;
    budget.traf_has_trun = false;
    let inner = boxes_fit(payload, file_len, depth, budget);
    let has_trun = budget.traf_has_trun;
    budget.traf_has_trun = prev;
    if !inner {
        return false;
    }
    if !has_trun {
        budget.empty_trafs = budget.empty_trafs.saturating_add(1);
        return budget.within_limit(file_len);
    }
    true
}

/// A sample table (a full box: version and flags, then a count and that many entries).
fn table_fits(kind: &[u8], body: &[u8], file_len: u64, budget: &mut FragmentBudget) -> bool {
    let entry = match kind {
        b"stts" | b"ctts" | b"co64" => 8,
        b"stsc" => 12,
        b"stco" | b"stss" => 4,
        b"stsz" => {
            let (Some(size), Some(count)) = (be32(body, 4), be32(body, 8)) else { return false };
            if size != 0 {
                return size <= file_len;
            }
            let Some(entries) = body.get(12..) else { return false };
            return count <= entries.len() as u64 / 4
                && entries.as_chunks::<4>().0.iter().take(count as usize).all(|s| u32::from_be_bytes(*s) as u64 <= file_len);
        }
        b"trun" => return trun_fits(body, file_len, budget),
        b"tfhd" => return tfhd_fits(body, file_len),
        // `mvex`'s default sample size, used when a fragment run gives none.
        b"trex" => return be32(body, 16).is_some_and(|size| size <= file_len),
        _ => return true,
    };
    be32(body, 4).is_some_and(|count| count <= body.len().saturating_sub(8) as u64 / entry)
}

/// A track fragment run: its per-sample fields must fit the box, and every sample size it gives
/// must fit the file (symphonia reads each sample whole at that size). A run without a size field
/// takes the default checked in `tfhd` / `trex`. Symphonia steps through every sample a run
/// claims, also in a run with no per-sample fields, whose count no entry bounds, and walks
/// retained fragment run lists on every packet. A sample takes at least a byte of the file, so
/// all runs may claim no more samples than the file has bytes, and `samples` times the largest
/// `moof`'s run count plus file-wide empty runs/trafs/moofs must stay within `file_len` bounds.
fn trun_fits(body: &[u8], file_len: u64, budget: &mut FragmentBudget) -> bool {
    budget.traf_has_trun = true;
    let (Some(flags), Some(count)) = (be32(body, 0), be32(body, 4)) else { return false };
    budget.samples = budget.samples.saturating_add(count);
    if budget.samples > file_len {
        return false;
    }
    budget.moof_runs = budget.moof_runs.saturating_add(1);
    budget.max_runs = budget.max_runs.max(budget.moof_runs);
    if count == 0 {
        budget.empty_runs = budget.empty_runs.saturating_add(1);
    }
    if !budget.within_limit(file_len) {
        return false;
    }
    let entry = [0x100u64, 0x200, 0x400, 0x800].iter().filter(|bit| flags & *bit != 0).count() as u64 * 4;
    let at = 8 + if flags & 0x1 != 0 { 4 } else { 0 } + if flags & 0x4 != 0 { 4 } else { 0 };
    if entry != 0 && count > body.len().saturating_sub(at) as u64 / entry {
        return false;
    }
    if flags & 0x200 == 0 {
        return true;
    }
    let size_at = at + if flags & 0x100 != 0 { 4 } else { 0 };
    (0..count).all(|i| be32(body, size_at + i as usize * entry as usize).is_some_and(|size| size <= file_len))
}

/// A track fragment header: its default sample size, when present, must fit the file.
fn tfhd_fits(body: &[u8], file_len: u64) -> bool {
    let Some(flags) = be32(body, 0) else { return false };
    let at = 8 + [0x1u64, 0x2, 0x8].iter().filter(|bit| flags & *bit != 0).map(|bit| if *bit == 0x1 { 8 } else { 4 }).sum::<usize>();
    if flags & 0x10 == 0 {
        return true;
    }
    be32(body, at).is_some_and(|size| size <= file_len)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An MP4 whose `stsc` count asks for far more entries than the file holds.
    fn mp4_with_huge_stsc() -> Vec<u8> {
        let stsc = [&24u32.to_be_bytes()[..], b"stsc", &[0, 0, 0, 0], &u32::MAX.to_be_bytes(), &[0; 8]].concat();
        let stbl = [&(stsc.len() as u32 + 8).to_be_bytes()[..], b"stbl", &stsc].concat();
        let moov = [&(stbl.len() as u32 + 8).to_be_bytes()[..], b"moov", &stbl].concat();
        [&16u32.to_be_bytes()[..], b"ftyp", b"isom", &[0; 4], &moov].concat()
    }

    #[test]
    fn a_prefixed_mp4_is_checked_where_symphonia_starts_it() {
        let mp4 = mp4_with_huge_stsc();
        assert!(!tables_fit(&mp4));
        assert!(!probe_fits(&mp4));
        let prefixed = [&b"junk before the file "[..], &mp4].concat();
        assert_eq!(crate::Container::sniff(&prefixed), crate::Container::Unknown);
        assert!(tables_fit(&prefixed), "offset 0 sees no MP4 boxes");
        assert!(!probe_fits(&prefixed));
        let far = [&vec![0u8; PROBE_SEARCH_LIMIT + 16][..], &mp4].concat();
        assert!(probe_fits(&far), "past the probe window symphonia never reads it as an MP4");
    }

    #[test]
    fn short_tails_and_cut_top_level_boxes() {
        let ftyp = [&16u32.to_be_bytes()[..], b"ftyp", b"isom", &[0; 4]].concat();
        assert!(tables_fit(&[&ftyp[..], &[0, 0, 1]].concat()));
        assert!(tables_fit(&[&ftyp[..], &100u32.to_be_bytes(), b"mdat"].concat()));
        assert!(!tables_fit(&[&ftyp[..], &100u32.to_be_bytes(), b"moov"].concat()));
    }

    /// A box with `kind` and `payload`.
    fn mp4_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        [&(payload.len() as u32 + 8).to_be_bytes()[..], kind, payload].concat()
    }

    /// An MP4 whose `ftyp` is followed by one top-level box `parent` holding `payload`.
    fn mp4_with(parent: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        [&16u32.to_be_bytes()[..], b"ftyp", b"isom", &[0; 4], &mp4_box(parent, payload)].concat()
    }

    /// In a fragmented MP4 the sample sizes come from `trun` entries or the `tfhd` / `trex`
    /// defaults, not from `stsz`; each must fit the file like an `stsz` entry.
    #[test]
    fn fragment_sample_sizes_must_fit_the_file() {
        let trex = |size: u32| {
            mp4_with(
                b"moov",
                &mp4_box(b"mvex", &mp4_box(b"trex", &[&[0; 4][..], &1u32.to_be_bytes(), &[0; 8], &size.to_be_bytes(), &[0; 4]].concat())),
            )
        };
        assert!(!tables_fit(&trex(u32::MAX)), "the default sample size is past the file");
        assert!(tables_fit(&trex(1)));

        let tfhd = |flags: u32, base: Option<u64>, size: Option<u32>| {
            let mut payload = Vec::new();
            payload.extend_from_slice(&flags.to_be_bytes());
            payload.extend_from_slice(&1u32.to_be_bytes());
            if let Some(base) = base {
                payload.extend_from_slice(&base.to_be_bytes());
            }
            if let Some(size) = size {
                payload.extend_from_slice(&size.to_be_bytes());
            }
            mp4_with(b"moof", &mp4_box(b"traf", &mp4_box(b"tfhd", &payload)))
        };
        assert!(!tables_fit(&tfhd(0x10, None, Some(u32::MAX))), "the header's default sample size is past the file");
        assert!(tables_fit(&tfhd(0x10, None, Some(1))));
        assert!(!tables_fit(&tfhd(0x11, Some(0), Some(u32::MAX))), "the size follows the base offset");

        let trun = |flags: u32, count: u32, entries: &[u32]| {
            let mut payload = Vec::new();
            payload.extend_from_slice(&flags.to_be_bytes());
            payload.extend_from_slice(&count.to_be_bytes());
            for e in entries {
                payload.extend_from_slice(&e.to_be_bytes());
            }
            mp4_with(b"moof", &mp4_box(b"traf", &mp4_box(b"trun", &payload)))
        };
        assert!(!tables_fit(&trun(0x200, 1, &[u32::MAX])), "a run's sample size is past the file");
        assert!(tables_fit(&trun(0x200, 1, &[1])));
        assert!(!tables_fit(&trun(0x200 | 0x100, 1, &[0, u32::MAX])), "the size follows the duration");
        assert!(tables_fit(&trun(0x200 | 0x100, 1, &[0, 1])));
        assert!(!tables_fit(&trun(0x200, 10, &[1])), "ten samples claimed, one entry in the box, within the file length");
        assert!(!tables_fit(&trun(0, u32::MAX, &[])), "a run with no per-sample fields claims more samples than the file has bytes");
        assert!(tables_fit(&trun(0, 4, &[])));

        // Runs that each claim fewer samples than the file has bytes, but more together.
        let runs = |count: u32| {
            let run = mp4_box(b"trun", &[&[0; 4][..], &count.to_be_bytes()].concat());
            mp4_with(b"moof", &mp4_box(b"traf", &[&run[..], &run, &run].concat()))
        };
        let len = runs(0).len() as u32;
        assert!(!tables_fit(&runs(len / 2)), "three runs of half the file's length each");
        assert!(tables_fit(&runs(len / 4)));
    }

    #[test]
    fn fragment_run_work_is_bounded_by_file_length() {
        let entryless_trun = |count: u32| mp4_box(b"trun", &[&[0; 4][..], &count.to_be_bytes()].concat());
        let traf_of = |runs: usize, count: u32| mp4_box(b"traf", &entryless_trun(count).repeat(runs));

        // Many small entry-less runs whose total samples fit in the file, but whose
        // `runs * samples` product exceeds the file-length budget.
        let flood = mp4_with(b"moof", &traf_of(100, 8));
        assert!(100 * 8 <= flood.len(), "total samples alone pass the sample-count check");
        assert!(!tables_fit(&flood), "100 runs * 800 samples exceeds 16 * file_len");

        // Control: the same sample count in a single run passes once the file holds those bytes.
        let single = [&mp4_with(b"moof", &traf_of(1, 800))[..], &mp4_box(b"mdat", &[0; 800])].concat();
        assert!(tables_fit(&single));

        // Many zero-sample runs in a second `traf` of the same `moof` still stall `sample_timing`
        // when another `traf` in that `moof` carries samples.
        let empty_traf = mp4_with(b"moof", &[&traf_of(1, 100)[..], &traf_of(100, 0)].concat());
        assert!(100 <= empty_traf.len());
        assert!(!tables_fit(&empty_traf), "zero-sample runs multiply the other track's sample lookups");

        let one_empty_traf = [&mp4_with(b"moof", &[&traf_of(1, 100)[..], &traf_of(1, 0)].concat())[..], &mp4_box(b"mdat", &[0; 100])].concat();
        assert!(tables_fit(&one_empty_traf));

        // Splitting across multiple `moof`s still bounds `samples * max_runs`, while separate
        // single-run `moof`s do not multiply against each other.
        let ftyp = [&16u32.to_be_bytes()[..], b"ftyp", b"isom", &[0; 4]].concat();
        let multi_moof_bad = [&ftyp[..], &mp4_box(b"moof", &traf_of(40, 8)).repeat(40)].concat();
        assert!(40 * 40 * 8 <= multi_moof_bad.len());
        assert!(!tables_fit(&multi_moof_bad), "40 moofs * 40 runs * 8 samples exceeds 16 * file_len");

        let multi_moof_ok = [&ftyp[..], &mp4_box(b"moof", &traf_of(1, 200)).repeat(20), &mp4_box(b"mdat", &[0; 4000])].concat();
        assert!(20 * 4000 > 16 * multi_moof_ok.len(), "a global runs * samples product would wrongly reject this");
        assert!(tables_fit(&multi_moof_ok), "separate single-run moofs stay linear");

        // Multi-run 1-byte-sample audio (same shape as 8 kHz 8-bit mono with 8 runs of 1000
        // samples per 1 s `moof`) must pass.
        let multi_run_audio = [&ftyp[..], &mp4_box(b"moof", &traf_of(8, 1000)).repeat(10), &mp4_box(b"mdat", &[0; 80_000])].concat();
        assert!(tables_fit(&multi_run_audio), "valid multi-run fragments stay accepted");

        // Cross-`moof` zero-sample runs must be rejected in either fragment order.
        let empty_moof = mp4_box(b"moof", &traf_of(100, 0));
        let data_moof = mp4_box(b"moof", &traf_of(1, 100));
        let mdat = mp4_box(b"mdat", &[0; 100]);
        assert!(!tables_fit(&[&ftyp[..], &empty_moof, &data_moof, &mdat].concat()), "empty runs before sample moof");
        assert!(!tables_fit(&[&ftyp[..], &data_moof, &empty_moof, &mdat].concat()), "empty runs after sample moof");

        // Empty `moof`s with no `traf`/`trun` at all must be rejected in either order.
        let bare_moofs = mp4_box(b"moof", &[]).repeat(100);
        assert!(!tables_fit(&[&ftyp[..], &bare_moofs, &data_moof, &mdat].concat()), "bare moofs before sample moof");
        assert!(!tables_fit(&[&ftyp[..], &data_moof, &bare_moofs, &mdat].concat()), "bare moofs after sample moof");

        // Repeated `moof`s carrying an inactive run-less `traf` alongside an active `traf` must
        // also be rejected because the inactive track never advances `cur_seg`.
        let empty_traf_box = mp4_box(b"traf", &mp4_box(b"tfhd", &[0; 8]));
        let mixed_moofs = mp4_box(b"moof", &[&empty_traf_box[..], &traf_of(1, 10)].concat()).repeat(100);
        let mixed_mdat = mp4_box(b"mdat", &[0; 1000]);
        assert!(!tables_fit(&[&ftyp[..], &mixed_moofs, &mixed_mdat].concat()), "inactive run-less trafs multiply lookups");
    }
}

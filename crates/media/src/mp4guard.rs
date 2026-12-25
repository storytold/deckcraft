//! Checks an MP4's box tree before symphonia reads it. Symphonia's MP4 reader reserves memory
//! from the entry counts in the sample tables (and reads each sample whole at its sample size,
//! from `stsz` or, in a fragmented file, from `trun` entries and the `tfhd` / `trex` defaults)
//! without checking them against the file, so a damaged count asks for gigabytes and the process
//! aborts — an allocation failure cannot be caught. A file passes when every box fits inside its
//! parent, every table's and run's entries fit inside its box, every sample fits inside the
//! file, the fragment runs together claim no more samples than the file has bytes, and the
//! cumulative run-list lookups implied by each `moof` stay bounded by the file length.

/// Boxes whose payload is a sequence of boxes.
const CONTAINERS: [&[u8; 4]; 11] = [b"moov", b"trak", b"mdia", b"minf", b"stbl", b"edts", b"dinf", b"udta", b"mvex", b"moof", b"traf"];

/// Maximum cumulative per-`moof` `runs * samples` work allowed, as a multiple of the file length.
/// Symphonia walks a fragment's `trun` list from the start on every packet (for every track in
/// `sample_timing`, and again in `sample_data`), so bounding only the sample count still lets many
/// small entry-less runs stall decoding quadratically. A single-run fragment always scores
/// `samples <= file_len`; a multiplier of 4 also admits multi-track fragments (up to 4 tracks even
/// at 1 byte per sample, and far more for typical compressed packets).
const MAX_RUN_WORK_PER_BYTE: u64 = 4;

/// Running fragment bounds tracked across a box-tree walk.
#[derive(Default)]
struct FragmentBudget {
    /// Total samples claimed by all `trun` boxes seen so far.
    samples: u64,
    /// Cumulative `moof_runs * moof_samples` across every `moof` seen so far.
    work: u64,
    /// `(runs, samples)` seen inside the current `moof`.
    moof: (u64, u64),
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

/// `budget` tracks claimed fragment samples and cumulative per-`moof` run-walk work (`trun_fits`).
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
            let prev = std::mem::replace(&mut budget.moof, (0, 0));
            let inner = boxes_fit(bx.payload, file_len, depth + 1, budget);
            budget.moof = prev;
            inner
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
/// claims, also in a run with no per-sample fields, whose count no entry bounds, and walks the
/// fragment's run list from the start on every packet. A sample takes at least a byte of the file,
/// so all runs may claim no more samples than the file has bytes, and cumulative per-`moof`
/// `runs * samples` work may not exceed `MAX_RUN_WORK_PER_BYTE * file_len`.
fn trun_fits(body: &[u8], file_len: u64, budget: &mut FragmentBudget) -> bool {
    let (Some(flags), Some(count)) = (be32(body, 0), be32(body, 4)) else { return false };
    budget.samples = budget.samples.saturating_add(count);
    if budget.samples > file_len {
        return false;
    }
    // Incrementally add `(r + 1) * (s + count) - r * s = s + (r + 1) * count` for this `moof`.
    let (runs, moof_samples) = budget.moof;
    let runs = runs.saturating_add(1);
    let delta = moof_samples.saturating_add(runs.saturating_mul(count));
    budget.moof = (runs, moof_samples.saturating_add(count));
    budget.work = budget.work.saturating_add(delta);
    if budget.work > file_len.saturating_mul(MAX_RUN_WORK_PER_BYTE) {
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
        assert!(!tables_fit(&flood), "100 runs * 800 samples exceeds 4 * file_len");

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

        // Splitting across multiple `moof`s sums each `moof`'s work so it still cannot exceed the
        // budget, while separate single-run `moof`s do not multiply against each other.
        let ftyp = [&16u32.to_be_bytes()[..], b"ftyp", b"isom", &[0; 4]].concat();
        let multi_moof_bad = [&ftyp[..], &mp4_box(b"moof", &traf_of(20, 8)).repeat(20)].concat();
        assert!(20 * 20 * 8 <= multi_moof_bad.len());
        assert!(!tables_fit(&multi_moof_bad), "20 moofs * (20 runs * 160 samples) exceeds 4 * file_len");

        let multi_moof_ok = [&ftyp[..], &mp4_box(b"moof", &traf_of(1, 200)).repeat(5), &mp4_box(b"mdat", &[0; 1000])].concat();
        assert!(5 * 1000 > 4 * multi_moof_ok.len(), "a global runs * samples product would wrongly reject this");
        assert!(tables_fit(&multi_moof_ok), "separate single-run moofs stay linear");
    }
}

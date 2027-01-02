//! Keyframe-aligned stream-copy trim for finalized Clipline MP4s.

mod audio_mix;
mod files;
mod model;
mod parse;
mod tables;

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{Cursor, Read, Seek, Write};
use std::ops::Range;
use std::path::Path;

use crate::fragment::{fragment_moof_len, mdat_header_len};
use crate::{FragSampleRef, HybridMp4Writer, SourceSample, TrackConfig};

use self::audio_mix::mix_selected_opus_audio_tracks;
use self::model::{ParsedMovie, ParsedTrack, SampleRecord, select_trim_range, validate_range};
use self::parse::{
    finalized_movie_track_counts, finalized_movie_video_codecs, finalized_movie_video_stream,
    media_track_counts_reader,
    parse_movie,
};
pub(crate) use self::parse::parse_track_cfg;
use self::tables::read_finalized_moov_bytes;

pub use self::files::{
    extract_audio_tracks_file,
    remux_with_mixed_audio_track_file, remux_with_selected_audio_tracks_file,
    trim_keyframe_aligned_file,
};
pub use self::model::{
    MediaTrackCounts, MediaVideoCodec, MediaVideoStream, TrimError, TrimInfo, VideoJoinKey,
};
#[cfg(test)]
pub(crate) use self::model::fixtures;

pub fn trim_keyframe_aligned(
    input: &[u8],
    start_s: f64,
    end_s: f64,
) -> Result<(Vec<u8>, TrimInfo), TrimError> {
    let mut out = Cursor::new(Vec::new());
    let info = trim_keyframe_aligned_to_writer(input, start_s, end_s, &mut out)?;
    Ok((out.into_inner(), info))
}

fn trim_keyframe_aligned_to_writer<W: Write + Seek>(
    input: &[u8],
    start_s: f64,
    end_s: f64,
    output: W,
) -> Result<TrimInfo, TrimError> {
    validate_range(start_s, end_s)?;
    let movie = parse_movie(input)?;
    let selection = select_trim_range(&movie, start_s, end_s)?;

    let mut selected: Vec<Vec<FragSampleRef<'_>>> = Vec::with_capacity(movie.tracks.len());
    let mut starts: Vec<Vec<u64>> = Vec::with_capacity(movie.tracks.len());
    for (idx, track) in movie.tracks.iter().enumerate() {
        let records: Vec<&SampleRecord> = if idx == selection.video_idx {
            track.samples[selection.start_idx..selection.end_idx]
                .iter()
                .collect()
        } else {
            track
                .samples
                .iter()
                .filter(|sample| selection.contains_start(sample.start_ticks, track.timescale))
                .collect()
        };
        starts.push(
            records
                .iter()
                .map(|sample| selection.rebase_start(sample.start_ticks, track.timescale))
                .collect::<Result<_, _>>()?,
        );
        selected.push(
            records
                .iter()
                .map(|sample| sample.to_frag_sample_ref(input))
                .collect::<Result<_, _>>()?,
        );
    }

    let tracks: Vec<TrackConfig> = movie.tracks.iter().map(|t| t.cfg.clone()).collect();
    let mut writer = HybridMp4Writer::new_multi(output, tracks)?;
    write_timed_frag_samples(&mut writer, &selected, &starts)?;
    let _ = writer.finalize()?;

    Ok(selection.info(start_s, end_s))
}

pub fn remux_with_selected_audio_tracks(
    input: &[u8],
    selected_audio_track_indices: &[u32],
) -> Result<Vec<u8>, TrimError> {
    let movie = parse_movie(input)?;
    let selected = selected_audio_index_set(&movie, selected_audio_track_indices)?;

    let mut tracks = Vec::new();
    let mut selected_samples: Vec<Vec<FragSampleRef<'_>>> = Vec::new();
    let mut starts = Vec::new();
    let mut audio_idx = 0usize;
    for track in &movie.tracks {
        let keep = match track.cfg {
            TrackConfig::Video(_) => true,
            TrackConfig::Audio(_) => {
                let keep = selected.contains(&audio_idx);
                audio_idx += 1;
                keep
            }
        };
        if !keep {
            continue;
        }
        tracks.push(track.cfg.clone());
        starts.push(
            track
                .samples
                .iter()
                .map(|sample| sample.start_ticks)
                .collect(),
        );
        selected_samples.push(
            track
                .samples
                .iter()
                .map(|sample| sample.to_frag_sample_ref(input))
                .collect::<Result<_, _>>()?,
        );
    }

    let mut out = Cursor::new(Vec::new());
    let mut writer = HybridMp4Writer::new_multi(&mut out, tracks)?;
    write_timed_frag_samples(&mut writer, &selected_samples, &starts)?;
    let _ = writer.finalize()?;
    Ok(out.into_inner())
}

pub fn media_track_counts(input: &[u8]) -> Result<MediaTrackCounts, TrimError> {
    finalized_movie_track_counts(input)
}

pub fn media_track_counts_file(path: &Path) -> Result<MediaTrackCounts, TrimError> {
    let mut file = File::open(path)?;
    media_track_counts_reader(&mut file)
}

pub fn media_video_codecs(input: &[u8]) -> Result<Vec<MediaVideoCodec>, TrimError> {
    finalized_movie_video_codecs(input)
}

pub fn media_video_codecs_file(path: &Path) -> Result<Vec<MediaVideoCodec>, TrimError> {
    let mut file = File::open(path)?;
    let moov = read_finalized_moov_bytes(&mut file)?;
    finalized_movie_video_codecs(&moov)
}

/// Describe a file's only video track without reading the media payload.
pub fn media_video_stream_file(path: &Path) -> Result<MediaVideoStream, TrimError> {
    let mut file = File::open(path)?;
    let source_len = usize::try_from(file.metadata()?.len())
        .map_err(|_| TrimError::Unsupported("source file is too large to address".into()))?;
    let moov = read_finalized_moov_bytes(&mut file)?;
    finalized_movie_video_stream(&moov, source_len)
}

/// Read finalized movie metadata without reading the media payload.
pub fn media_track_counts_and_duration_file(
    path: &Path,
) -> Result<(MediaTrackCounts, Option<f64>), TrimError> {
    let mut file = File::open(path)?;
    let moov = read_finalized_moov_bytes(&mut file)?;
    Ok((
        finalized_movie_track_counts(&moov)?,
        crate::walker::movie_duration_s(&moov),
    ))
}

pub fn movie_duration_s_file(path: &Path) -> Result<Option<f64>, TrimError> {
    let mut file = File::open(path)?;
    let moov = read_finalized_moov_bytes(&mut file)?;
    Ok(crate::walker::movie_duration_s(&moov))
}

pub fn remux_with_mixed_audio_track(
    input: &[u8],
    selected_audio_track_indices: &[u32],
) -> Result<Vec<u8>, TrimError> {
    let movie = parse_movie(input)?;
    let selected = selected_audio_index_set(&movie, selected_audio_track_indices)?;
    if selected.is_empty() {
        return remux_with_selected_audio_tracks(input, selected_audio_track_indices);
    }

    let mut tracks = Vec::new();
    let mut selected_samples: Vec<Vec<FragSampleRef<'_>>> = Vec::new();
    let mut starts = Vec::new();
    for track in &movie.tracks {
        if matches!(track.cfg, TrackConfig::Video(_)) {
            tracks.push(track.cfg.clone());
            starts.push(
                track
                    .samples
                    .iter()
                    .map(|sample| sample.start_ticks)
                    .collect(),
            );
            selected_samples.push(
                track
                    .samples
                    .iter()
                    .map(|sample| sample.to_frag_sample_ref(input))
                    .collect::<Result<_, _>>()?,
            );
        }
    }

    let selected_audio_tracks = selected_audio_tracks(&movie, &selected);
    let mixed_audio = mix_selected_opus_audio_tracks(input, &selected_audio_tracks)?;
    if !mixed_audio.samples.is_empty() || tracks.is_empty() {
        tracks.push(TrackConfig::Audio(mixed_audio.cfg));
        selected_samples.push(
            mixed_audio
                .samples
                .iter()
                .map(|sample| FragSampleRef {
                    data: &sample.data,
                    duration: sample.duration,
                    is_sync: sample.is_sync,
                })
                .collect(),
        );
        starts.push(mixed_audio.start_ticks);
    }

    let mut out = Cursor::new(Vec::new());
    let mut writer = HybridMp4Writer::new_multi(&mut out, tracks)?;
    write_timed_frag_samples(&mut writer, &selected_samples, &starts)?;
    let _ = writer.finalize()?;
    Ok(out.into_inner())
}

pub(crate) fn selected_audio_index_set(
    movie: &ParsedMovie,
    selected_audio_track_indices: &[u32],
) -> Result<BTreeSet<usize>, TrimError> {
    let selected: BTreeSet<usize> = selected_audio_track_indices
        .iter()
        .map(|&idx| idx as usize)
        .collect();
    if selected.len() != selected_audio_track_indices.len() {
        return Err(TrimError::InvalidRange(
            "audio track selection contains duplicates".into(),
        ));
    }

    let audio_count = movie
        .tracks
        .iter()
        .filter(|track| matches!(track.cfg, TrackConfig::Audio(_)))
        .count();
    if let Some(invalid) = selected.iter().find(|&&idx| idx >= audio_count) {
        return Err(TrimError::InvalidRange(format!(
            "audio track index {invalid} is outside the clip's {audio_count} audio tracks"
        )));
    }
    Ok(selected)
}

pub(crate) fn selected_audio_tracks<'a>(
    movie: &'a ParsedMovie,
    selected: &BTreeSet<usize>,
) -> Vec<&'a ParsedTrack> {
    let mut audio_idx = 0usize;
    let mut tracks = Vec::new();
    for track in &movie.tracks {
        if matches!(track.cfg, TrackConfig::Audio(_)) {
            if selected.contains(&audio_idx) {
                tracks.push(track);
            }
            audio_idx += 1;
        }
    }
    tracks
}

// Keep even the last track's data comfortably inside a signed trun offset.
const MAX_FRAGMENT_BYTES: u64 = 1 << 30;
const MIN_KEYFRAME_FRAGMENT_SECONDS: u64 = 1;
const MAX_FRAGMENT_SECONDS: u64 = 2;

fn write_timed_frag_samples<W: Write + Seek>(
    writer: &mut HybridMp4Writer<W>,
    samples: &[Vec<FragSampleRef<'_>>],
    starts: &[Vec<u64>],
) -> Result<(), TrimError> {
    write_timed_samples(
        writer,
        samples,
        starts,
        MAX_FRAGMENT_BYTES,
        |sample| (sample.data.len() as u64, sample.duration, sample.is_sync),
        HybridMp4Writer::write_fragment_multi_borrowed,
    )
}

pub(crate) fn write_timed_source_samples<R: Read + Seek, W: Write + Seek>(
    writer: &mut HybridMp4Writer<W>,
    source: &mut R,
    samples: &[Vec<SourceSample>],
    starts: &[Vec<u64>],
) -> Result<(), TrimError> {
    write_timed_samples(
        writer,
        samples,
        starts,
        MAX_FRAGMENT_BYTES,
        |sample| (u64::from(sample.size), sample.duration, sample.is_sync),
        |writer, refs| writer.write_fragment_multi_from_source(source, refs),
    )
}

pub(crate) fn write_timed_source_samples_from_sources<W: Write + Seek>(
    writer: &mut HybridMp4Writer<W>,
    sources: &mut [&mut dyn crate::writer::ReadSeek],
    samples: &[Vec<SourceSample>],
    starts: &[Vec<u64>],
) -> Result<(), TrimError> {
    write_timed_samples(
        writer,
        samples,
        starts,
        MAX_FRAGMENT_BYTES,
        |sample| (u64::from(sample.size), sample.duration, sample.is_sync),
        |writer, refs| writer.write_fragment_multi_from_sources(sources, refs),
    )
}

fn write_timed_samples<T, W: Write + Seek>(
    writer: &mut HybridMp4Writer<W>,
    samples: &[Vec<T>],
    starts: &[Vec<u64>],
    byte_cap: u64,
    meta: impl Fn(&T) -> (u64, u32, bool),
    mut write: impl FnMut(&mut HybridMp4Writer<W>, &[&[T]]) -> std::io::Result<()>,
) -> Result<(), TrimError> {
    let tracks: Vec<_> = writer.track_configs().collect();
    if tracks.len() != samples.len() || samples.len() != starts.len() {
        return Err(TrimError::Corrupt(
            "timed track sample/start count mismatch".into(),
        ));
    }
    let scales: Vec<_> = tracks
        .iter()
        .map(|track| u128::from(track.timescale()))
        .collect();
    let video: Vec<_> = tracks
        .iter()
        .map(|track| matches!(track, TrackConfig::Video(_)))
        .collect();
    for (track, starts) in samples.iter().zip(starts) {
        if track.len() != starts.len() {
            return Err(TrimError::Corrupt(
                "timed sample start/duration count mismatch".into(),
            ));
        }
        let mut end = 0;
        for (sample, &start) in track.iter().zip(starts) {
            if start < end {
                return Err(TrimError::Unsupported(
                    "overlapping or backward sample presentation times".into(),
                ));
            }
            end = start
                .checked_add(u64::from(meta(sample).1))
                .ok_or_else(|| TrimError::Corrupt("sample timeline overflow".into()))?;
        }
    }

    let mut ranges = vec![0..0; tracks.len()];
    let mut refs = vec![&[][..]; tracks.len()];
    let mut run_ends = vec![0; tracks.len()];
    let next = |ranges: &[Range<usize>]| {
        ranges
            .iter()
            .enumerate()
            .filter_map(|(track, range)| starts[track].get(range.end).map(|&start| (track, start)))
            .min_by(|&(a, ta), &(b, tb)| {
                (u128::from(ta) * scales[b])
                    .cmp(&(u128::from(tb) * scales[a]))
                    .then_with(|| video[b].cmp(&video[a]))
            })
    };
    while let Some((first_track, first_start)) = next(&ranges) {
        let first_scale = scales[first_track];
        let mut payload = 0_u64;
        let mut run_count = 0;
        let mut sample_count = 0;
        while let Some((index, start)) = next(&ranges) {
            let range = &mut ranges[index];
            let (size, duration, sync) = meta(&samples[index][range.end]);
            let new_run = range.start == range.end;
            let elapsed = u128::from(start) * first_scale - u128::from(first_start) * scales[index];
            let ticks_per_second = first_scale * scales[index];
            let discontinuity = !new_run && run_ends[index] != start;
            let keyframe_boundary = !new_run && video[index] && sync;
            if sample_count != 0
                && (discontinuity
                    || elapsed >= u128::from(MAX_FRAGMENT_SECONDS) * ticks_per_second
                    || keyframe_boundary
                        && elapsed >= u128::from(MIN_KEYFRAME_FRAGMENT_SECONDS) * ticks_per_second)
            {
                break;
            }
            let next_payload = payload
                .checked_add(size)
                .ok_or_else(|| TrimError::Corrupt("fragment payload size overflow".into()))?;
            let next_runs = run_count + usize::from(new_run);
            let moof_size = fragment_moof_len(next_runs, sample_count + 1);
            let mdat_size =
                mdat_header_len(next_payload).map_err(|e| TrimError::Unsupported(e.to_string()))?;
            if moof_size + mdat_size as u64 + next_payload > byte_cap {
                if sample_count == 0 {
                    return Err(TrimError::Unsupported(
                        "sample exceeds the trim fragment byte limit".into(),
                    ));
                }
                break;
            }
            payload = next_payload;
            run_count = next_runs;
            sample_count += 1;
            run_ends[index] = start + u64::from(duration);
            range.end += 1;
        }
        for (index, range) in ranges.iter().enumerate() {
            if range.start != range.end {
                let start = starts[index][range.start];
                if start != writer.track_decode_time(index)? {
                    writer.set_track_decode_time_exact(index, start)?;
                }
            }
            refs[index] = &samples[index][range.clone()];
        }
        write(writer, &refs)?;
        for range in &mut ranges {
            range.start = range.end;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::model::fixtures::*;
    use super::parse::parse_movie;
    use super::*;
    use crate::{FragSample, VideoCodecParams};

    #[test]
    fn remux_handles_an_empty_audio_track_and_an_empty_audio_trim_window() {
        let mut writer = HybridMp4Writer::new_multi(Cursor::new(Vec::new()), tracks()).unwrap();
        writer.write_fragment_multi(&[&video_gop(0), &[]]).unwrap();
        let input = writer.finalize().unwrap().into_inner();
        let remuxed = remux_with_selected_audio_tracks(&input, &[0]).unwrap();
        assert!(parse_movie(&remuxed).unwrap().tracks[1].samples.is_empty());

        let mut writer = HybridMp4Writer::new_multi(Cursor::new(Vec::new()), tracks()).unwrap();
        writer.write_fragment_multi(&[&video_gop(0), &[]]).unwrap();
        writer.set_track_decode_time(1, 48_000).unwrap();
        writer
            .write_fragment_multi(&[&video_gop(10), &audio_packets(0)])
            .unwrap();
        let input = writer.finalize().unwrap().into_inner();
        let (trimmed, _) = trim_keyframe_aligned(&input, 0.0, 0.5).unwrap();
        assert!(parse_movie(&trimmed).unwrap().tracks[1].samples.is_empty());
    }

    #[test]
    fn timed_remux_interleaves_gops_and_preserves_staggered_track_gaps() {
        let mut video = video_gop(0);
        video.extend(video_gop(10));
        video.extend(video_gop(20));
        let audio = audio_packets(0);
        let video_starts: Vec<_> = (0..30)
            .map(|i| i * 9000 + if i >= 20 { 4500 } else { 0 })
            .collect();
        let audio_starts: Vec<_> = (0..50)
            .map(|i| i * 960 + if i >= 25 { 105_600 } else { 4_800 })
            .collect();
        let starts = [video_starts, audio_starts];
        let mut writer = HybridMp4Writer::new_multi(Cursor::new(Vec::new()), tracks()).unwrap();
        let samples = [video, audio];
        let borrowed = samples.each_ref().map(|samples| {
            samples
                .iter()
                .map(|sample| FragSampleRef {
                    data: &sample.data,
                    duration: sample.duration,
                    is_sync: sample.is_sync,
                })
                .collect()
        });
        write_timed_frag_samples(&mut writer, &borrowed, &starts).unwrap();
        let bytes = writer.finalize().unwrap().into_inner();
        let movie = parse_movie(&bytes).unwrap();
        for (track, starts) in movie.tracks.iter().zip(&starts) {
            assert!(track
                .samples
                .iter()
                .map(|s| s.start_ticks)
                .eq(starts.iter().copied()));
        }
        let video = &movie.tracks[0].samples;
        let audio = &movie.tracks[1].samples;
        assert_eq!(video[19].duration, 9000);
        assert!(video[0].offset < audio[0].offset);
        assert!(audio[0].offset < video[10].offset);
        assert!(video[20].offset < audio[25].offset);
    }

    #[test]
    fn remux_groups_all_keyframe_video_into_second_long_fragments() {
        use crate::walker::{children, find, walk};

        let TrackConfig::Video(video) = video_track() else {
            unreachable!()
        };
        let samples: Vec<_> = (0..65)
            .map(|frame| FragSample {
                data: vec![frame],
                duration: 3_000,
                is_sync: true,
            })
            .collect();
        let mut writer = HybridMp4Writer::new(Cursor::new(Vec::new()), video).unwrap();
        writer.write_fragment(&samples).unwrap();
        let input = writer.finalize().unwrap().into_inner();
        let output = remux_with_selected_audio_tracks(&input, &[]).unwrap();
        let top = walk(&output);
        let hidden = &output[top[1].payload_offset as usize..top[2].offset as usize];
        let sample_counts: Vec<_> = walk(hidden)
            .iter()
            .filter(|b| b.fourcc == *b"moof")
            .map(|moof| {
                let fields = children(hidden, moof);
                let traf = find(&fields, b"traf").unwrap();
                let fields = children(hidden, traf);
                let trun = find(&fields, b"trun").unwrap().payload_offset as usize;
                u32::from_be_bytes(hidden[trun + 4..trun + 8].try_into().unwrap())
            })
            .collect();
        assert_eq!(sample_counts, [30, 30, 5]);
        let movie = parse_movie(&output).unwrap();
        assert_eq!(movie.tracks[0].samples.len(), samples.len());
        assert!(movie.tracks[0]
            .samples
            .iter()
            .enumerate()
            .all(|(index, sample)| sample.is_sync && sample.start_ticks == index as u64 * 3_000));
    }

    #[test]
    fn fragment_byte_budget_includes_headers_and_splits_an_oversized_gop() {
        use crate::walker::{children, find, walk};

        const CAP: u64 = 300;
        let data = [vec![b'V'; 6 * 80], vec![b'A'; 6 * 16]];
        let samples = [80, 16].map(|size| {
            (0..6)
                .map(|index| SourceSample {
                    offset: u64::from(index * size),
                    size,
                    duration: if size == 80 { 3_000 } else { 960 },
                    is_sync: size == 16 || index == 0,
                })
                .collect()
        });
        let starts = [
            (0..6).map(|index| index * 3_000).collect::<Vec<_>>(),
            (0..6)
                .map(|index| index * 960 + if index >= 3 { 80 } else { 0 })
                .collect(),
        ];
        let [mut video, mut audio] = data.each_ref().map(|bytes| Cursor::new(bytes.as_slice()));
        let sources: &mut [&mut dyn crate::writer::ReadSeek] = &mut [&mut video, &mut audio];
        let mut writer = HybridMp4Writer::new_multi(Cursor::new(Vec::new()), tracks()).unwrap();
        write_timed_samples(
            &mut writer,
            &samples,
            &starts,
            CAP,
            |sample| (u64::from(sample.size), sample.duration, sample.is_sync),
            |writer, refs| writer.write_fragment_multi_from_sources(sources, refs),
        )
        .unwrap();
        let bytes = writer.finalize().unwrap().into_inner();

        let top = walk(&bytes);
        let hidden = &bytes[top[1].payload_offset as usize..top[2].offset as usize];
        let boxes = walk(hidden);
        let mut emitted = [0, 0];
        for [moof, mdat] in boxes[1..].as_chunks::<2>().0 {
            assert_eq!((&moof.fourcc, &mdat.fourcc), (b"moof", b"mdat"));
            assert!(moof.size + mdat.size <= CAP);
            for traf in children(hidden, moof)
                .into_iter()
                .filter(|b| b.fourcc == *b"traf")
            {
                let fields = children(hidden, &traf);
                let tfhd = find(&fields, b"tfhd").unwrap().payload_offset as usize;
                let tfdt = find(&fields, b"tfdt").unwrap().payload_offset as usize;
                let trun = find(&fields, b"trun").unwrap().payload_offset as usize;
                let track =
                    u32::from_be_bytes(hidden[tfhd + 4..tfhd + 8].try_into().unwrap()) as usize - 1;
                let t = u64::from_be_bytes(hidden[tfdt + 4..tfdt + 12].try_into().unwrap());
                assert_eq!(t, starts[track][emitted[track]]);
                emitted[track] +=
                    u32::from_be_bytes(hidden[trun + 4..trun + 8].try_into().unwrap()) as usize;
                let offset = i32::from_be_bytes(hidden[trun + 8..trun + 12].try_into().unwrap());
                assert!(offset as u64 >= moof.size + 8 && (offset as u64) < CAP);
            }
        }
        assert_eq!(emitted, [6, 6]);
        assert!(boxes.len() > 3, "one GOP must span several fragments");
        let movie = parse_movie(&bytes).unwrap();
        for (index, track) in movie.tracks.iter().enumerate() {
            assert!(track
                .samples
                .iter()
                .map(|s| s.start_ticks)
                .eq(starts[index].iter().copied()));
            for (sample_index, record) in track.samples.iter().enumerate() {
                let expected = samples[index][sample_index];
                assert_eq!(
                    (record.size, record.duration, record.is_sync),
                    (expected.size, expected.duration, expected.is_sync)
                );
                let offset = expected.offset as usize;
                assert_eq!(
                    record.to_frag_sample_ref(&bytes).unwrap().data,
                    &data[index][offset..offset + expected.size as usize]
                );
            }
        }
    }

    #[test]
    fn opus_clock_comes_from_mdhd_even_when_input_rate_differs() {
        let mut input = clipline_fixture();
        let tag = input.windows(4).rposition(|w| w == b"dOps").unwrap();
        input[tag + 8..tag + 12].copy_from_slice(&44_100_u32.to_be_bytes());
        let out = remux_with_selected_audio_tracks(&input, &[0]).unwrap();
        assert_eq!(first_audio_config(&out).sample_rate, 48_000);
        assert_eq!(parse_movie(&out).unwrap().tracks[1].timescale, 48_000);
    }

    #[test]
    fn remux_accepts_edit_rounding_at_44100_ticks_per_second() {
        let TrackConfig::Video(mut video) = video_track() else {
            unreachable!()
        };
        video.timescale = 44_100;
        let mut writer = HybridMp4Writer::new(Cursor::new(Vec::new()), video).unwrap();
        let sample = FragSample {
            data: vec![0],
            duration: 1_001,
            is_sync: true,
        };
        writer.set_track_decode_time(0, 1_003).unwrap();
        writer
            .write_fragment(std::slice::from_ref(&sample))
            .unwrap();
        writer.set_track_decode_time(0, 3_017).unwrap();
        writer.write_fragment(&[sample]).unwrap();
        let bytes = writer.finalize().unwrap().into_inner();
        let out = remux_with_selected_audio_tracks(&bytes, &[]).unwrap();
        assert!(parse_movie(&out).unwrap().tracks[0]
            .samples
            .iter()
            .map(|sample| sample.start_ticks)
            .eq([1_003, 3_017]));
    }

    #[test]
    fn videos_on_different_clocks_cannot_be_joined() {
        let key = |timescale| {
            let video = crate::VideoTrackConfig::av1(128, 72, timescale, AV1_SEQ_OBU.to_vec());
            let mut writer = HybridMp4Writer::new(Cursor::new(Vec::new()), video).unwrap();
            writer.write_fragment(&video_gop(0)).unwrap();
            let bytes = writer.finalize().unwrap().into_inner();
            let stream = parse::finalized_movie_video_stream(&bytes, bytes.len()).unwrap();
            stream.join_key.expect("a joinable clip")
        };
        assert_eq!(key(90_000), key(90_000));
        assert_ne!(key(90_000), key(60_000));
    }

        #[test]
        fn remux_with_selected_audio_tracks_keeps_only_requested_audio() {
            let input = clipline_two_audio_fixture();
    
            let out = remux_with_selected_audio_tracks(&input, &[1]).unwrap();
            let movie = parse_movie(&out).unwrap();
    
            assert_eq!(movie.tracks.len(), 2, "video plus selected microphone");
            assert!(matches!(movie.tracks[0].cfg, TrackConfig::Video(_)));
            assert!(matches!(movie.tracks[1].cfg, TrackConfig::Audio(_)));
            assert!(out.windows(6).any(|w| w == b"V00000"));
            assert!(!out.windows(6).any(|w| w == b"A00000"));
            assert!(out.windows(6).any(|w| w == b"B00000"));
        }

        #[test]
        fn remux_with_selected_audio_tracks_can_emit_video_only() {
            let input = clipline_two_audio_fixture();
    
            let out = remux_with_selected_audio_tracks(&input, &[]).unwrap();
            let movie = parse_movie(&out).unwrap();
    
            assert_eq!(movie.tracks.len(), 1);
            assert!(matches!(movie.tracks[0].cfg, TrackConfig::Video(_)));
            assert!(out.windows(6).any(|w| w == b"V00000"));
            assert!(!out.windows(6).any(|w| w == b"A00000"));
            assert!(!out.windows(6).any(|w| w == b"B00000"));
        }

        #[test]
        fn remux_with_selected_audio_tracks_rejects_invalid_selection() {
            let input = clipline_two_audio_fixture();
    
            let err = remux_with_selected_audio_tracks(&input, &[2]).unwrap_err();
    
            assert!(
                err.to_string()
                    .contains("outside the clip's 2 audio tracks"),
                "{err}"
            );
        }

        #[test]
        fn media_track_counts_reports_video_and_audio_tracks() {
            assert_eq!(
                media_track_counts(&clipline_two_audio_fixture()).unwrap(),
                MediaTrackCounts { video: 1, audio: 2 }
            );
            assert_eq!(
                media_track_counts(&clipline_audio_only_fixture()).unwrap(),
                MediaTrackCounts { video: 0, audio: 1 }
            );
        }

        #[test]
        fn media_video_codecs_reports_each_supported_video_sample_entry() {
            let h264 = single_video_fixture(VideoCodecParams::H264 {
                sps: vec![vec![0x67, 0x42, 0x00, 0x1f]],
                pps: vec![vec![0x68, 0xce, 0x06, 0xe2]],
            });
            let hevc = single_video_fixture(VideoCodecParams::Hevc {
                vps: vec![vec![0x40, 0x01, 0x0c]],
                sps: vec![vec![0x42, 0x01, 0x01]],
                pps: vec![vec![0x44, 0x01, 0xc0]],
            });
    
            assert_eq!(
                media_video_codecs(&h264).unwrap(),
                vec![MediaVideoCodec::H264]
            );
            assert_eq!(
                media_video_codecs(&hevc).unwrap(),
                vec![MediaVideoCodec::Hevc]
            );
        }

        #[test]
        fn media_track_counts_file_reports_audio_only_fixture() {
            let unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "clipline-track-count-file-{}-{unique}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("audio-only.mp4");
            std::fs::write(&path, clipline_audio_only_fixture()).unwrap();
    
            let counts = media_track_counts_file(&path).unwrap();
    
            let _ = std::fs::remove_dir_all(&dir);
            assert_eq!(counts, MediaTrackCounts { video: 0, audio: 1 });
        }
}

//! A synthetic stereo FLAC with distinguishable channel values and existing audio controls.

use std::sync::Arc;

use craft_audio::flac::{Encoder, EncoderConfig, STREAMINFO_OFFSET};
use craft_opc::Package;
use craft_xml::Local;
use deckcraft_geom::Xfrm;
use deckcraft_model::{MediaClip, MediaId, Presentation, Shape, ShapeId, ShapeKind, defaults};

fn add_audio(p: &mut Presentation, media: MediaId) {
    let id = ShapeId(p.alloc_id().expect("shape ID"));
    Arc::make_mut(&mut p.slides[0]).shapes.push(Shape {
        id,
        xfrm: Some(Xfrm::new(40.0, 40.0, 40.0, 40.0)),
        kind: ShapeKind::Media(MediaClip { media, volume: 1.0, ..Default::default() }),
        ..Default::default()
    });
}

fn stereo_flac(left: &[i32], right: &[i32]) -> Vec<u8> {
    let mut enc = Encoder::new(EncoderConfig::new(48_000, 2, 32)).expect("FLAC encoder");
    let mut data = enc.header(&[]);
    data.extend_from_slice(&enc.encode(&[left, right]).expect("encode frames"));
    data.extend_from_slice(&enc.finish());
    let at = STREAMINFO_OFFSET as usize;
    data[at..at + 34].copy_from_slice(&enc.streaminfo());
    data
}

fn embedded_audio_targets(pkg: &Package) -> Vec<String> {
    let path = "ppt/slides/slide1.xml";
    let slide = craft_drawingml::xmlx::parse(pkg.get(path).expect("slide XML")).expect("parse slide");
    let rels = pkg.rels(path);
    let tree = slide.path(&[Local("cSld"), Local("spTree")]).expect("shape tree");
    tree.children(Local("pic"))
        .map(|pic| {
            let props = pic.path(&[Local("nvPicPr"), Local("nvPr")]).expect("media properties");
            let audio = props.child(Local("audioFile")).expect("standard audio element").attr_local("r:link").expect("audio link");
            let media = props.find(Local("media")).expect("media extension").attr_local("r:embed").expect("media embed");
            let audio_rel = rels.list.iter().find(|r| r.id == audio).expect("audio relationship");
            let media_rel = rels.list.iter().find(|r| r.id == media).expect("media relationship");
            assert_eq!(audio_rel.kind(), "audio");
            assert_eq!(media_rel.kind(), "media");
            assert!(!audio_rel.external && !media_rel.external);
            assert_eq!(audio_rel.target, media_rel.target);
            audio_rel.target.clone()
        })
        .collect()
}

#[test]
fn embedded_flac_exports_as_lossless_wav_without_changing_the_source() {
    let left = [0x4000_0001i32, -3, 0, 0x10000, 0x3FFF_FFFD, 5, 9, 11];
    let right = [0x2000_0003i32, 9, -0x2000_0005, 0, -0x1000_0003, 0, 8, 2];
    let flac = stereo_flac(&left, &right);
    let mut p = defaults::new_presentation(None);
    let flac_id = p.add_media("source.flac", "audio/flac", flac.clone()).expect("FLAC media");
    let wav = craft_audio::pcm_export::write_wav(&[0.5, -0.5], 1, 16_000, craft_audio::pcm_export::SampleFormat::Int16).expect("WAV control");
    let wav_id = p.add_media("control.wav", "audio/wav", wav.clone()).expect("WAV media");
    let m4a = include_bytes!("../../../media/tests/fixtures/tone.m4a");
    let m4a_id = p.add_media("control.m4a", "audio/mp4", m4a.to_vec()).expect("M4A media");
    p.add_media("unused.flac", "audio/flac", b"fLaC".to_vec()).expect("unreferenced media");
    for id in [flac_id, flac_id, wav_id, m4a_id] {
        add_audio(&mut p, id);
    }

    for (ext, part_type) in [("pptx", "presentation"), ("ppsx", "slideshow"), ("potx", "template")] {
        let bytes = if ext == "pptx" { deckcraft_pptx::export(&p) } else { deckcraft_pptx::export_as(&p, ext) }.expect("export");
        let pkg = Package::open(&bytes, &craft_pptx::LIMITS).expect("package");
        let types = pkg.content_types();
        assert_eq!(
            types.of("ppt/presentation.xml"),
            Some(format!("application/vnd.openxmlformats-officedocument.presentationml.{part_type}.main+xml").as_str())
        );
        assert!(!pkg.names().any(|part| part.ends_with(".flac")), "FLAC must not be packaged");
        let targets = embedded_audio_targets(&pkg);
        let [first, repeated, wav_target, m4a_target] = targets.as_slice() else { panic!("all four clips have audio relationships") };
        assert_eq!(first, repeated, "reusing an asset reuses its exported part");
        assert_ne!(first, wav_target);
        assert!(first.ends_with(".wav"));
        assert_eq!(types.of(first), Some("audio/wav"));
        assert_eq!(pkg.get(wav_target), Some(wav.as_slice()));
        assert_eq!(pkg.get(m4a_target), Some(m4a.as_slice()));

        let pcm = pkg.get(first).expect("converted audio");
        assert_eq!(&pcm[..4], b"RIFF");
        assert_eq!(&pcm[8..16], b"WAVEfmt ");
        assert_eq!(u16::from_le_bytes([pcm[20], pcm[21]]), 1, "integer PCM");
        assert_eq!(u16::from_le_bytes([pcm[22], pcm[23]]), 2, "stereo");
        assert_eq!(&pcm[24..28], &48_000u32.to_le_bytes());
        assert_eq!(&pcm[34..40], &[32, 0, b'd', b'a', b't', b'a']);
        let samples: Vec<u8> = left.iter().zip(&right).flat_map(|(&l, &r)| [l.to_le_bytes(), r.to_le_bytes()].into_iter().flatten()).collect();
        assert_eq!(&pcm[40..44], &(samples.len() as u32).to_le_bytes());
        assert_eq!(&pcm[44..], samples, "sample values and the stereo order survive");
    }
    let source = p.media(flac_id).expect("original FLAC media");
    assert_eq!(source.name, "source.flac");
    assert_eq!(source.content_type, "audio/flac");
    assert_eq!(source.data.as_slice(), flac);
}

#[test]
fn unreadable_embedded_flac_aborts_pptx_export() {
    let mut p = defaults::new_presentation(None);
    let id = p.add_media("broken.flac", "audio/flac", b"fLaC".to_vec()).expect("FLAC media");
    add_audio(&mut p, id);

    let error = deckcraft_pptx::export(&p).expect_err("referenced malformed FLAC");
    assert!(matches!(&error, deckcraft_pptx::PptxError::Write(reason) if reason.contains("broken.flac") && reason.contains("truncated")), "{error}");
}

use std::io::{Cursor, Write};
use std::sync::Arc;

use super::{Budget, Presentation, load, load_checked, load_within, read_entry, read_entry_max, save};
use deckcraft_model::chart::{Chart, ChartPart, ChartRel, ChartType};
use deckcraft_model::{Master, Shape, ShapeId, ShapeKind};
use serde_json::{Value, json};

const PART: &str = "ppt/embeddings/owned.xlsx";

fn fixture(payload: Vec<u8>) -> Presentation {
    // Construct through the old manifest representation: this also exercises compatibility.
    let mut part: ChartPart = serde_json::from_value(json!({
        "name": PART, "contentType": "application/zip", "bytes": []
    }))
    .unwrap();
    part.bytes = payload;
    let mut chart = Chart::sample(ChartType::Pie);
    chart.kept.rels.push(ChartRel {
        id: "rWorkbook".into(),
        rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/package".into(),
        target: "../embeddings/owned.xlsx".into(),
        part: PART.into(),
        external: false,
    });
    chart.kept.parts.push(part);
    let mut p = Presentation::default();
    let child = Shape { id: ShapeId(p.alloc_id().unwrap()), kind: ShapeKind::Chart(Box::new(chart)), ..Default::default() };
    let group = Shape {
        id: ShapeId(p.alloc_id().unwrap()),
        kind: ShapeKind::Group { children: vec![child], child: Default::default() },
        ..Default::default()
    };
    Arc::make_mut(&mut p.slides[0]).shapes = vec![group];
    p
}

fn part_json(value: &mut Value) -> Option<&mut Value> {
    if value.get("name").and_then(Value::as_str) == Some(PART) && value.get("contentType").is_some() {
        return Some(value);
    }
    match value {
        Value::Array(values) => values.iter_mut().find_map(part_json),
        Value::Object(values) => values.values_mut().find_map(part_json),
        _ => None,
    }
}

fn rewrite_manifest(bytes: &[u8], edit: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut json: Value = serde_json::from_slice(&read_entry(&mut z, "presentation.json").unwrap()).unwrap();
    edit(&mut json);
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..z.len() {
        let f = z.by_index(i).unwrap();
        if f.name() == "presentation.json" {
            out.start_file("presentation.json", zip::write::SimpleFileOptions::default()).unwrap();
            out.write_all(&serde_json::to_vec(&json).unwrap()).unwrap();
        } else {
            out.raw_copy_file(f).unwrap();
        }
    }
    out.finish().unwrap().into_inner()
}

#[test]
fn large_chart_payload_is_a_referenced_zip_entry() {
    let payload = vec![200; 3 * 1024 * 1024];
    let p = fixture(payload.clone());
    let bytes = save(&p).unwrap();
    let mut z = zip::ZipArchive::new(Cursor::new(bytes.as_slice())).unwrap();
    assert!(z.by_name("presentation.json").unwrap().size() < 128 * 1024, "binary chart bytes must not become JSON numbers");
    let mut manifest: Value = serde_json::from_slice(&read_entry(&mut z, "presentation.json").unwrap()).unwrap();
    let part = part_json(&mut manifest).unwrap();
    assert!(part.get("bytes").is_none(), "new manifests keep only metadata and a reference");
    let entry = part["nativeEntry"].as_str().unwrap();
    assert!(entry.starts_with("chart-parts/"));
    assert_eq!(read_entry(&mut z, entry).unwrap(), payload);
    assert!(read_entry_max(&mut z, entry, payload.len() as u64 - 1).is_err());
    assert_eq!(load(&bytes).unwrap(), p);
}

#[test]
fn chart_parts_share_media_byte_and_item_budgets() {
    let mut p = fixture(vec![7; 600]);
    p.add_media("a.bin", "application/octet-stream", vec![8; 600]).unwrap();
    let bytes = save(&p).unwrap();
    assert!(load_within(&bytes, Budget::media(1200, 2)).is_ok());
    assert!(load_within(&bytes, Budget::media(1199, 2)).is_err(), "chart payloads share the cumulative media budget");
    assert!(load_within(&bytes, Budget::media(1200, 1)).is_err(), "chart parts share the media item budget");
    let duplicated = rewrite_manifest(&bytes, |manifest| {
        let media = manifest["presentation"]["media"].as_array_mut().unwrap();
        media.push(media[0].clone());
    });
    assert!(load_within(&duplicated, Budget::media(1200, 2)).is_err(), "duplicate media IDs still count as listed items");
}

#[test]
fn legacy_inline_chart_bytes_are_budgeted_and_preserved() {
    let mut p = fixture(vec![9; 600]);
    p.add_media("a.bin", "application/octet-stream", vec![8; 600]).unwrap();
    let legacy = rewrite_manifest(&save(&p).unwrap(), |manifest| {
        let part = part_json(manifest).unwrap().as_object_mut().unwrap();
        part.remove("nativeEntry");
        part.insert("bytes".into(), json!(vec![9_u8; 600]));
    });
    assert_eq!(load_within(&legacy, Budget::media(1200, 2)).unwrap().0, p);
    assert!(load_within(&legacy, Budget::media(1199, 2)).is_err());
    assert!(load_within(&legacy, Budget::media(1200, 1)).is_err());
}

#[test]
fn chart_payloads_in_every_shape_owner_get_distinct_entries() {
    let mut p = fixture(vec![42; 4096]);
    let shapes = p.slides[0].shapes.clone();
    let master = Arc::make_mut(&mut p.masters[0]);
    master.shapes = shapes.clone();
    master.layouts[0].shapes = shapes.clone();
    p.notes_master = Some(Arc::new(Master { shapes: shapes.clone(), ..Default::default() }));
    p.handout_master = Some(Arc::new(Master { shapes, ..Default::default() }));
    let bytes = save(&p).unwrap();
    let z = zip::ZipArchive::new(Cursor::new(bytes.as_slice())).unwrap();
    assert_eq!(z.file_names().filter(|name| name.starts_with("chart-parts/")).count(), 5);
    assert_eq!(load(&bytes).unwrap(), p);
}

#[test]
fn missing_or_corrupt_chart_payload_is_reported() {
    let p = fixture(b"SYNTHETIC-CHART-PAYLOAD-0123456789".to_vec());
    let bytes = save(&p).unwrap();
    let mut z = zip::ZipArchive::new(Cursor::new(bytes.as_slice())).unwrap();
    let mut json: Value = serde_json::from_slice(&read_entry(&mut z, "presentation.json").unwrap()).unwrap();
    let name = part_json(&mut json).unwrap()["nativeEntry"].as_str().unwrap().to_owned();
    let start = z.by_name(&name).unwrap().data_start() as usize;
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..z.len() {
        let f = z.by_index(i).unwrap();
        if f.name() != name {
            out.raw_copy_file(f).unwrap();
        }
    }
    let missing = out.finish().unwrap().into_inner();
    let (q, damaged) = load_checked(&missing).unwrap();
    assert_eq!(damaged.len(), 1, "{damaged:?}");
    let ShapeKind::Group { children, .. } = &q.slides[0].shapes[0].kind else { panic!("group") };
    let ShapeKind::Chart(chart) = &children[0].kind else { panic!("chart") };
    assert!(chart.kept.parts[0].bytes.is_empty());
    let mut corrupt = bytes.clone();
    corrupt[start] ^= 0xff;
    assert!(load_checked(&corrupt).is_err());
}

#[test]
fn chart_references_cannot_alias_other_members_or_mix_inline_bytes() {
    let p = fixture(vec![3; 10]);
    let bytes = save(&p).unwrap();
    for entry in ["media/1", "chart-parts/../0", "chart-parts/00", "chart-parts/-1"] {
        let changed = rewrite_manifest(&bytes, |manifest| {
            part_json(manifest).unwrap()["nativeEntry"] = json!(entry);
        });
        assert!(load(&changed).is_err(), "accepted {entry}");
    }
    let ambiguous = rewrite_manifest(&bytes, |manifest| {
        part_json(manifest).unwrap()["bytes"] = json!([3]);
    });
    assert!(load(&ambiguous).is_err());

    let mut p = p;
    let ShapeKind::Group { children, .. } = &mut Arc::make_mut(&mut p.slides[0]).shapes[0].kind else { panic!("group") };
    let ShapeKind::Chart(chart) = &mut children[0].kind else { panic!("chart") };
    chart.kept.parts.push(chart.kept.parts[0].clone());
    let aliased = rewrite_manifest(&save(&p).unwrap(), |manifest| {
        fn alias(value: &mut Value) {
            if let Some(entry) = value.get_mut("nativeEntry") {
                *entry = json!("chart-parts/0");
            }
            match value {
                Value::Array(values) => values.iter_mut().for_each(alias),
                Value::Object(values) => values.values_mut().for_each(alias),
                _ => {}
            }
        }
        alias(manifest);
    });
    assert!(load(&aliased).is_err(), "one ZIP member must not be inflated repeatedly");
}

fn with_two_parts() -> Presentation {
    let mut p = fixture(vec![3; 10]);
    let ShapeKind::Group { children, .. } = &mut Arc::make_mut(&mut p.slides[0]).shapes[0].kind else { panic!("group") };
    let ShapeKind::Chart(chart) = &mut children[0].kind else { panic!("chart") };
    let mut second = chart.kept.parts[0].clone();
    second.bytes = vec![4; 10];
    chart.kept.parts.push(second);
    p
}

#[test]
fn corrupt_chart_members_stop_before_reusing_the_inflation_budget() {
    let mut bytes = save(&with_two_parts()).unwrap();
    let offsets: Vec<_> = {
        let mut z = zip::ZipArchive::new(Cursor::new(bytes.as_slice())).unwrap();
        (0..2).map(|i| z.by_name(&format!("chart-parts/{i}")).unwrap().data_start() as usize).collect()
    };
    for offset in offsets {
        bytes[offset] ^= 0xff;
    }
    // A failed CRC may already have inflated bytes. Continuing with the same remaining
    // budget would let each corrupt member consume that work budget again.
    let result = load_within(&bytes, Budget::media(10, 2));
    assert!(result.is_err(), "two corrupt 10-byte members must not reuse a 10-byte budget");
    assert!(result.unwrap_err().to_string().contains("chart-parts/0"));
}

#[test]
fn duplicate_physical_zip_names_are_indexed_and_inflated_once() {
    let mut bytes = save(&with_two_parts()).unwrap();
    // ZipWriter refuses duplicate names. Forge equal-length local/central-directory names
    // instead, to exercise ZipArchive's duplicate-name indexing on an untrusted archive.
    let original = b"chart-parts/1";
    let mut replaced = 0;
    for offset in 0..=bytes.len() - original.len() {
        if &bytes[offset..offset + original.len()] == original {
            bytes[offset + original.len() - 1] = b'0';
            replaced += 1;
        }
    }
    assert_eq!(replaced, 2);
    let z = zip::ZipArchive::new(Cursor::new(bytes.as_slice())).unwrap();
    assert_eq!(z.file_names().filter(|n| n.starts_with("chart-parts/")).count(), 1);
    let (q, damaged) = load_within(&bytes, Budget::media(10, 2)).unwrap();
    assert_eq!(damaged.len(), 1, "the second reference is missing, not inflated again");
    let ShapeKind::Group { children, .. } = &q.slides[0].shapes[0].kind else { panic!("group") };
    let ShapeKind::Chart(chart) = &children[0].kind else { panic!("chart") };
    assert_eq!(chart.kept.parts[0].bytes, vec![4; 10]);
    assert!(chart.kept.parts[1].bytes.is_empty());
}

#[test]
fn clipboard_chart_parts_share_a_stricter_media_budget_than_native_files() {
    let mut p = fixture(vec![7; 32 << 20]);
    p.add_media("a.bin", "application/octet-stream", vec![8]).unwrap();
    let bytes = save(&p).unwrap();
    assert!(super::load_clipboard_checked(&bytes).is_err(), "the chart and media together exceed 32 MiB");
    assert_eq!(load(&bytes).unwrap(), p, "native files retain their larger budget");
    // The exact boundary remains usable when no media consumes the shared budget.
    p.media.clear();
    assert!(super::load_clipboard_checked(&save(&p).unwrap()).is_ok());
}

#[test]
fn clipboard_manifest_inflation_is_bounded_separately() {
    let bytes = save(&Presentation::default()).unwrap();
    let mut z = zip::ZipArchive::new(Cursor::new(bytes.as_slice())).unwrap();
    let mut manifest = read_entry(&mut z, "presentation.json").unwrap();
    // JSON permits trailing whitespace: tiny archives exercise the actual inflated limit.
    let limit = super::CLIPBOARD_BUDGET.manifest as usize;
    for size in [limit - 1, limit, limit + 1] {
        manifest.resize(size, b' ');
        let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
        out.start_file("presentation.json", zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)).unwrap();
        out.write_all(&manifest).unwrap();
        let bytes = out.finish().unwrap().into_inner();
        assert_eq!(super::load_clipboard_checked(&bytes).is_ok(), size <= limit, "{size}");
        assert!(load(&bytes).is_ok(), "native manifest limits are unchanged");
    }
}

#[test]
fn clipboard_stops_on_corrupt_media_and_caps_payload_items() {
    let mut p = Presentation::default();
    p.add_media("a.png", "image/png", b"CLIPBOARD-MEDIA-CRC".to_vec()).unwrap();
    let mut bytes = save(&p).unwrap();
    let at = bytes.windows(19).position(|w| w == b"CLIPBOARD-MEDIA-CRC").unwrap();
    bytes[at] ^= 0xff;
    assert!(super::load_clipboard_checked(&bytes).is_err());
    assert_eq!(load_checked(&bytes).unwrap().1.len(), 1, "native damage recovery stays available");
    p.media.clear();
    for i in 0_u32..4097 {
        p.add_media("item.bin", "application/octet-stream", i.to_le_bytes().to_vec()).unwrap();
    }
    let bytes = save(&p).unwrap();
    assert!(super::load_clipboard_checked(&bytes).is_err());
    assert!(load_checked(&bytes).is_ok());
}

#[test]
fn clipboard_payload_bytes_admit_the_exact_combined_boundary() {
    let limit = super::CLIPBOARD_BUDGET.total as usize;
    for total in [limit - 1, limit, limit + 1] {
        let mut p = fixture(vec![7; total - 1]);
        p.add_media("one.bin", "application/octet-stream", vec![1]).unwrap();
        let result = super::load_clipboard_checked(&save(&p).unwrap());
        assert_eq!(result.is_ok(), total <= limit, "{total}");
        if let Ok((loaded, damaged)) = result {
            assert!(damaged.is_empty());
            let mut restored = loaded.media[0].data.len();
            deckcraft_model::walk(&loaded.slides[0].shapes, &mut |shape, _| {
                if let ShapeKind::Chart(chart) = &shape.kind {
                    restored += chart.kept.parts.iter().map(|part| part.bytes.len()).sum::<usize>();
                }
            });
            assert_eq!(restored, total);
        }
    }
}

#[test]
fn clipboard_item_count_admits_the_exact_combined_boundary() {
    let limit = super::CLIPBOARD_BUDGET.items;
    for count in [limit - 1, limit, limit + 1] {
        let mut p = fixture(vec![1]);
        let media = p.add_media("item.bin", "application/octet-stream", vec![2]).unwrap();
        let ShapeKind::Group { children, .. } = &mut Arc::make_mut(&mut p.slides[0]).shapes[0].kind else { panic!("group") };
        let ShapeKind::Chart(chart) = &mut children[0].kind else { panic!("chart") };
        chart.kept.parts = vec![chart.kept.parts[0].clone(); count - 1];
        // Supported legacy inline chart parts keep the physical entry count below its separate
        // cap, so the logical media-plus-chart item boundary is exercised independently.
        let manifest = json!({"format": "deckcraft", "version": 1, "generator": "synthetic clipboard boundary", "presentation": p});
        let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
        out.start_file("presentation.json", zip::write::SimpleFileOptions::default()).unwrap();
        out.write_all(&serde_json::to_vec(&manifest).unwrap()).unwrap();
        out.start_file(format!("media/{}", media.0), zip::write::SimpleFileOptions::default()).unwrap();
        out.write_all(&[2]).unwrap();
        let result = super::load_clipboard_checked(&out.finish().unwrap().into_inner());
        assert_eq!(result.is_ok(), count <= limit, "{count} media plus chart items");
        if let Ok((loaded, damaged)) = result {
            assert!(damaged.is_empty());
            let mut restored = loaded.media.len();
            deckcraft_model::walk(&loaded.slides[0].shapes, &mut |shape, _| {
                if let ShapeKind::Chart(chart) = &shape.kind {
                    restored += chart.kept.parts.len();
                }
            });
            assert_eq!(restored, count);
        }
    }
}

#[test]
fn clipboard_entry_count_includes_unreferenced_package_members() {
    let bytes = save(&Presentation::default()).unwrap();
    let mut input = zip::ZipArchive::new(Cursor::new(bytes.as_slice())).unwrap();
    let manifest = read_entry(&mut input, "presentation.json").unwrap();
    let limit = super::CLIPBOARD_BUDGET.items;
    for entries in [limit - 1, limit, limit + 1] {
        let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
        out.start_file("presentation.json", zip::write::SimpleFileOptions::default()).unwrap();
        out.write_all(&manifest).unwrap();
        for index in 0..entries - 1 {
            out.start_file(format!("unused/{index}"), zip::write::SimpleFileOptions::default()).unwrap();
        }
        let result = super::load_clipboard_checked(&out.finish().unwrap().into_inner());
        assert_eq!(result.is_ok(), entries <= limit, "{entries} physical package entries");
    }
}

#[test]
fn clipboard_entry_budget_counts_duplicate_central_directory_names() {
    let bytes = save(&Presentation::default()).unwrap();
    let mut input = zip::ZipArchive::new(Cursor::new(bytes.as_slice())).unwrap();
    let manifest = read_entry(&mut input, "presentation.json").unwrap();
    let limit = super::CLIPBOARD_BUDGET.items;
    for entries in [limit - 1, limit, limit + 1] {
        let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
        out.start_file("presentation.json", zip::write::SimpleFileOptions::default()).unwrap();
        out.write_all(&manifest).unwrap();
        for index in 0..entries - 1 {
            out.start_file(format!("unused/{index:04}"), zip::write::SimpleFileOptions::default()).unwrap();
        }
        let mut bytes = out.finish().unwrap().into_inner();
        // Contributor-authored ZIP fixture: make every unused local/central name the same,
        // preserving all lengths and offsets. ZipArchive's name index collapses these records.
        let mut at = 0;
        while let Some(offset) = bytes[at..].windows(7).position(|part| part == b"unused/") {
            let digits = at + offset + 7;
            bytes[digits..digits + 4].copy_from_slice(b"same");
            at = digits + 4;
        }
        assert_eq!(zip::ZipArchive::new(Cursor::new(&bytes)).unwrap().len(), 2);
        assert_eq!(super::load_clipboard_checked(&bytes).is_ok(), entries <= limit, "{entries} repeated-name entries");
    }
}

#[test]
fn clipboard_entry_guard_handles_zip64_prefixes_and_archive_comments() {
    let original = save(&Presentation::default()).unwrap();
    let mut input = zip::ZipArchive::new(Cursor::new(original.as_slice())).unwrap();
    let manifest = read_entry(&mut input, "presentation.json").unwrap();
    let limit = super::CLIPBOARD_BUDGET.items;
    for zip64 in [false, true] {
        for prefix in [false, true] {
            for entries in [limit, limit + 1] {
                let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
                out.set_comment("Contributor-authored comment with a non-directory PK\u{1}\u{2} marker");
                if zip64 {
                    out.set_zip64_comment(Some("Contributor-authored ZIP64 footer"));
                }
                out.start_file("presentation.json", zip::write::SimpleFileOptions::default().large_file(zip64)).unwrap();
                out.write_all(&manifest).unwrap();
                for index in 0..entries - 1 {
                    out.start_file(format!("unused/{index}"), zip::write::SimpleFileOptions::default()).unwrap();
                }
                let mut bytes = out.finish().unwrap().into_inner();
                if prefix {
                    drop(bytes.splice(0..0, b"Contributor-authored executable prefix".iter().copied()));
                }
                assert_eq!(super::load_clipboard_checked(&bytes).is_ok(), entries <= limit, "zip64={zip64}, prefix={prefix}, entries={entries}");
            }
        }
    }
}

#[test]
fn clipboard_refuses_missing_linked_media_while_native_loading_keeps_links() {
    let mut p = Presentation::default();
    let id = p.add_media("linked.png", "image/png", Vec::new()).unwrap();
    p.media.iter_mut().find(|m| m.id == id).unwrap().link = Some("https://example.invalid/owned-test-picture.png".into());
    let bytes = save(&p).unwrap();
    assert!(load_checked(&bytes).unwrap().1.is_empty(), "native linked-only media is intentional");
    assert!(super::load_clipboard_checked(&bytes).is_err(), "clipboard import must not accept a missing resource");
}

//! Independent M2-07 fixtures and byte/pixel oracles, shared by both backends.
use super::*;

fn gps_exif(endian: Endian, orientation: u16) -> Vec<u8> {
    let mut bytes = vec![0xa5; 352];
    bytes[..2].copy_from_slice(match endian {
        Endian::Little => b"II",
        Endian::Big => b"MM",
    });
    endian.put_short(&mut bytes[2..], 42);
    endian.put_long(&mut bytes[4..], 8);
    endian.put_short(&mut bytes[8..], 4);
    let description = b"M2-07 camera description\0";
    endian.entry(&mut bytes[10..], 0x010e, 2, description.len() as u32, 80);
    // Deliberately put GPS before Orientation and Exif so compaction must move
    // retained inline fields and the retained child pointer, including padding.
    endian.entry(&mut bytes[22..], 0x8825, 4, 1, 192);
    endian.entry(&mut bytes[34..], 0x0112, 3, 1, 0xa5a5a5a5);
    endian.put_short(&mut bytes[42..], orientation);
    endian.entry(&mut bytes[46..], 0x8769, 4, 1, 112);
    endian.put_long(&mut bytes[58..], 0);
    bytes[80..80 + description.len()].copy_from_slice(description);
    endian.put_short(&mut bytes[112..], 3);
    endian.entry(&mut bytes[114..], 0x829a, 5, 1, 280);
    endian.entry(&mut bytes[126..], 0x9000, 7, 4, 0);
    bytes[134..138].copy_from_slice(b"0231");
    endian.entry(&mut bytes[138..], 0xa005, 4, 1, 160);
    endian.put_long(&mut bytes[150..], 0);
    endian.put_short(&mut bytes[160..], 1);
    endian.entry(&mut bytes[162..], 1, 2, 4, 0);
    bytes[170..174].copy_from_slice(b"R98\0");
    endian.put_long(&mut bytes[174..], 0);
    endian.put_long(&mut bytes[280..], 1);
    endian.put_long(&mut bytes[284..], 125);
    gps_leaf(endian, &mut bytes, 192, 288);
    bytes
}

fn gps_leaf(endian: Endian, bytes: &mut [u8], at: usize, values: usize) {
    endian.put_short(&mut bytes[at..], 4);
    endian.entry(&mut bytes[at + 2..], 1, 2, 2, 0);
    bytes[at + 10..at + 12].copy_from_slice(b"N\0");
    endian.entry(&mut bytes[at + 14..], 2, 5, 3, values as u32);
    endian.entry(&mut bytes[at + 26..], 3, 2, 2, 0);
    bytes[at + 34..at + 36].copy_from_slice(b"E\0");
    endian.entry(&mut bytes[at + 38..], 4, 5, 3, values as u32 + 24);
    endian.put_long(&mut bytes[at + 50..], 0);
    for (index, value) in [31, 1, 13, 1, 4537, 100, 121, 1, 28, 1, 1659, 100]
        .into_iter()
        .enumerate()
    {
        endian.put_long(&mut bytes[values + index * 4..], value);
    }
}

// This oracle only describes allowed changes to a hand-built layout; it never
// invokes the production EXIF editor or reads offsets produced by that editor.
fn expected_exif(before: &[u8], endian: Endian) -> Vec<u8> {
    let mut expected = before.to_vec();
    endian.put_short(&mut expected[8..], 3);
    expected[22..46].copy_from_slice(&before[34..58]);
    endian.put_short(&mut expected[30..], 1);
    expected[46..62].fill(0);
    expected[192..246].fill(0);
    expected[288..336].fill(0);
    expected
}

fn assert_no_gps(bytes: &[u8]) {
    let endian = Endian::of(bytes);
    let mut pending = vec![endian.long(&bytes[4..]) as usize];
    let mut visited = std::collections::BTreeSet::new();
    while let Some(at) = pending.pop() {
        assert!(visited.insert(at), "output oracle found cyclic/shared IFD");
        let count = usize::from(endian.short(&bytes[at..]));
        for index in 0..count {
            let entry = at + 2 + index * 12;
            let tag = endian.short(&bytes[entry..]);
            assert_ne!(tag, 0x8825, "GPS link remains in output IFD");
            if matches!(tag, 0x8769 | 0xa005) {
                pending.push(endian.long(&bytes[entry + 8..]) as usize);
            }
        }
        let next = endian.long(&bytes[at + 2 + count * 12..]);
        if next != 0 {
            pending.push(next as usize);
        }
    }
}

fn exif_matrix(backend: &dyn ProcessingBackend) {
    let dir = tempfile::tempdir().unwrap();
    for (order, endian) in [Endian::Little, Endian::Big].into_iter().enumerate() {
        for orientation in [1, 6] {
            let original = gps_exif(endian, orientation);
            let expected = expected_exif(&original, endian);
            for (i, input) in EXIF_CONTAINERS.into_iter().enumerate() {
                let source = dir.path().join(format!(
                    "gps-{order}-{orientation}-{i}.{}",
                    input.extension()
                ));
                fixture(
                    &source,
                    input,
                    &Payloads {
                        exif: Some(original.clone()),
                        ..Default::default()
                    },
                    Some(SRGB),
                );
                for (j, target) in EXIF_CONTAINERS.into_iter().enumerate() {
                    let output = dir.path().join(format!(
                        "clean-{order}-{orientation}-{i}-{j}.{}",
                        target.extension()
                    ));
                    let control = dir.path().join(format!(
                        "preserve-{order}-{orientation}-{i}-{j}.{}",
                        target.extension()
                    ));
                    let mut job = request(backend, &source, target);
                    job.export.color = ColorPolicy::PreserveIcc;
                    run(backend, &job, &control);
                    job.export.metadata = MetadataPolicy::RemoveGps;
                    let verification = run(backend, &job, &output);
                    assert!(verification.method.contains("metadata remove_gps"));
                    let observed = decoded(&output);
                    assert_eq!(observed.exif.as_deref(), Some(expected.as_slice()));
                    assert_no_gps(observed.exif.as_deref().unwrap());
                    assert_eq!(observed.icc.as_deref(), Some(SRGB));
                    assert_eq!(observed.xmp, None);
                    let actual = image::open(&output).unwrap().to_rgba8();
                    assert_eq!(
                        actual,
                        image::open(&control).unwrap().to_rgba8(),
                        "GPS removal changed decoded pixels"
                    );
                    if !matches!(target, Container::Jpeg) {
                        let mut reference = image::open(&source).unwrap();
                        reference.apply_orientation(
                            image::metadata::Orientation::from_exif(orientation as u8).unwrap(),
                        );
                        let reference = reference.to_rgba8();
                        assert_eq!(actual.dimensions(), reference.dimensions());
                        let tolerance =
                            if backend.id() == "vips" && matches!(input, Container::Jpeg) {
                                3
                            } else {
                                0
                            };
                        assert!(
                            actual
                                .as_raw()
                                .iter()
                                .zip(reference.as_raw())
                                .all(|(a, b)| a.abs_diff(*b) <= tolerance)
                        );
                    }
                }
            }
        }
    }
}

// A single-strip RGB TIFF built without the production TIFF reader/writer. Both
// byte orders include a root GPS leaf, retained description, Orientation and ICC.
fn gps_tiff(endian: Endian) -> Vec<u8> {
    let mut bytes = vec![0; 1024 + (WIDTH * HEIGHT * 3) as usize];
    bytes[..2].copy_from_slice(match endian {
        Endian::Little => b"II",
        Endian::Big => b"MM",
    });
    endian.put_short(&mut bytes[2..], 42);
    endian.put_long(&mut bytes[4..], 8);
    let description = b"M2-07 camera description\0";
    let fields = [
        (256, 4, 1, WIDTH),
        (257, 4, 1, HEIGHT),
        (258, 3, 3, 256),
        (259, 3, 1, 1),
        (262, 3, 1, 2),
        (270, 2, description.len() as u32, 264),
        (273, 4, 1, 1024),
        (274, 3, 1, 1),
        (277, 3, 1, 3),
        (278, 4, 1, HEIGHT),
        (279, 4, 1, WIDTH * HEIGHT * 3),
        (284, 3, 1, 1),
        (34675, 7, SRGB.len() as u32, 512),
        (34853, 4, 1, 320),
    ];
    endian.put_short(&mut bytes[8..], fields.len() as u16);
    for (index, (tag, kind, count, value)) in fields.into_iter().enumerate() {
        let at = 10 + index * 12;
        endian.entry(&mut bytes[at..], tag, kind, count, value);
        if kind == 3 && count == 1 {
            bytes[at + 8..at + 12].fill(0);
            endian.put_short(&mut bytes[at + 8..], value as u16);
        }
    }
    endian.put_long(&mut bytes[178..], 0);
    for at in [256, 258, 260] {
        endian.put_short(&mut bytes[at..], 8);
    }
    bytes[264..264 + description.len()].copy_from_slice(description);
    gps_leaf(endian, &mut bytes, 320, 400);
    assert!(512 + SRGB.len() <= 1024);
    bytes[512..512 + SRGB.len()].copy_from_slice(SRGB);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let at = 1024 + ((y * WIDTH + x) * 3) as usize;
            bytes[at..at + 3].copy_from_slice(&[
                (x * 5) as u8,
                (y * 9) as u8,
                (x * 2 + y * 3) as u8,
            ]);
        }
    }
    bytes
}

fn tiff_round_trip(backend: &dyn ProcessingBackend) {
    let dir = tempfile::tempdir().unwrap();
    for (i, endian) in [Endian::Little, Endian::Big].into_iter().enumerate() {
        let source = dir.path().join(format!("gps-{i}.tiff"));
        let output = dir.path().join(format!("clean-{i}.tiff"));
        let before = gps_tiff(endian);
        assert!(tiff_tag(&before, 34853).is_some());
        fs::write(&source, &before).unwrap();
        let mut job = request(backend, &source, Container::Tiff);
        job.export.metadata = MetadataPolicy::RemoveGps;
        job.export.color = ColorPolicy::PreserveIcc;
        run(backend, &job, &output);
        let actual = fs::read(&output).unwrap();
        assert!(tiff_tag(&actual, 34853).is_none());
        assert_eq!(
            tiff_tag(&actual, 270).as_deref(),
            Some(b"M2-07 camera description\0".as_slice())
        );
        assert_eq!(decoded(&output).icc.as_deref(), Some(SRGB));
        assert_eq!(
            image::open(&output).unwrap().to_rgba8(),
            image::open(&source).unwrap().to_rgba8()
        );
        // The source's coordinate array is neither attached nor copied as an
        // unreachable orphan when the output container is freshly encoded.
        assert!(!actual.windows(48).any(|w| w == &before[400..448]));
        let limits = SchedulerConfig {
            max_input_bytes: 100,
            ..SchedulerConfig::default()
        };
        rejected(
            backend,
            &job,
            &dir.path().join(format!("budget-{i}.tiff")),
            ErrorKind::BudgetExceeded,
            &limits,
            false,
        );
    }
}

fn tiff_rejections(backend: &dyn ProcessingBackend) {
    let dir = tempfile::tempdir().unwrap();
    for (order, endian) in [Endian::Little, Endian::Big].into_iter().enumerate() {
        for case in 0..12 {
            let mut bytes = gps_tiff(endian);
            let kind = match case {
                0 => {
                    endian.put_short(&mut bytes[168..], 3);
                    ErrorKind::SourceUnreadable
                }
                1 => {
                    endian.put_long(&mut bytes[170..], 2);
                    ErrorKind::SourceUnreadable
                }
                2 => {
                    endian.put_long(&mut bytes[370..], 8);
                    ErrorKind::UnsupportedPolicy
                }
                3 => {
                    endian.put_short(&mut bytes[322..], 0xc001);
                    ErrorKind::UnsupportedPolicy
                }
                4..=7 => {
                    let value = [1024, 512, 264, 8][case - 4];
                    endian.put_long(&mut bytes[342..], value);
                    ErrorKind::SourceUnreadable
                }
                8 => {
                    endian.put_short(&mut bytes[10..], 34853);
                    ErrorKind::SourceUnreadable
                }
                9 => {
                    endian.put_long(&mut bytes[90..], u32::MAX);
                    ErrorKind::SourceUnreadable
                }
                10 => {
                    endian.put_short(&mut bytes[10..], 34665);
                    ErrorKind::UnsupportedPolicy
                }
                _ => {
                    endian.put_short(&mut bytes[320..], 4096);
                    ErrorKind::BudgetExceeded
                }
            };
            let source = dir.path().join(format!("bad-{order}-{case}.tiff"));
            fs::write(&source, &bytes).unwrap();
            let mut job = request(backend, &source, Container::Tiff);
            job.export.metadata = MetadataPolicy::RemoveGps;
            rejected(
                backend,
                &job,
                &dir.path().join(format!("bad-out-{order}-{case}.tiff")),
                kind,
                &SchedulerConfig::default(),
                true,
            );
        }
    }
}

fn no_gps_is_valid(backend: &dyn ProcessingBackend) {
    let dir = tempfile::tempdir().unwrap();
    for (i, container) in ALL_CONTAINERS.into_iter().enumerate() {
        let source = dir
            .path()
            .join(format!("untagged-{i}.{}", container.extension()));
        fixture(&source, container, &Payloads::default(), None);
        for (j, target) in ALL_CONTAINERS.into_iter().enumerate() {
            let output = dir
                .path()
                .join(format!("untagged-out-{i}-{j}.{}", target.extension()));
            let mut job = request(backend, &source, target);
            job.export.metadata = MetadataPolicy::RemoveGps;
            run(backend, &job, &output);
            assert_payloads(&output, &Payloads::default());
        }
    }
}

#[test]
fn raster_remove_gps_erases_storage_preserves_other_exif_pixels_and_icc() {
    exif_matrix(&RasterBackend);
}
#[test]
fn raster_remove_gps_accepts_both_tiff_orders_and_preserves_flat_fields() {
    tiff_round_trip(&RasterBackend);
}
#[test]
fn raster_remove_gps_rejects_tiff_aliases_unknown_pointers_and_budgets() {
    tiff_rejections(&RasterBackend);
}
#[test]
fn raster_remove_gps_without_gps_is_valid_for_all_four_containers() {
    no_gps_is_valid(&RasterBackend);
}

#[test]
#[ignore = "requires pinned libvips >=8.19 with JPEG/PNG/WebP/TIFF codecs"]
fn native_remove_gps_bytes_pixels_icc_and_rejections() {
    let backend = VipsBackend::load(None, SchedulerConfig::default().backend_threads).unwrap();
    exif_matrix(&backend);
    tiff_round_trip(&backend);
    tiff_rejections(&backend);
    no_gps_is_valid(&backend);
}

use imag2_app::{
    AdapterConfig, AppService,
    preview::{PreviewConfig, PreviewRequest, PreviewService},
};
use imag2_core::*;
use std::path::Path;

#[test]
#[ignore = "requires native NVIDIA AV1 decoding, libvips and the optional 5K AVIF sample"]
fn unspecified_avif_desktop_previews() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../03378_artistpointatsunset_5120x2880nv.avif");
    if !source.is_file() {
        eprintln!("optional AVIF sample absent");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let service = PreviewService::new(
        AppService::new(AdapterConfig::default()),
        PreviewConfig {
            directory: dir.path().to_owned(),
            ..PreviewConfig::default()
        },
    )
    .unwrap();
    let cancel = CancellationToken::default();
    let mut request = PreviewRequest {
        source,
        workflow: Workflow::example(),
        branch: "output".into(),
        maximum_edge: 384,
        scheduler: SchedulerConfig::default(),
    };
    for thumbnail in [false, true] {
        if thumbnail {
            request.maximum_edge = 96;
            request.workflow.nodes[1].kind = NodeKind::Operation {
                operation: Operation::Resize {
                    width: 96,
                    height: 96,
                    fit: Fit::Inside,
                    upscale: false,
                },
            };
            let NodeKind::Export { export } = &mut request.workflow.nodes[2].kind else {
                panic!("expected example output");
            };
            export.encoder = EncoderConfig::Png {
                compression: PngCompression::Fast,
            };
            export.color = ColorPolicy::ConvertSrgb;
        }
        let quick = service.render_interactive(&request, &cancel).unwrap();
        let exact = service.render(&request, &cancel).unwrap();
        for view in [&quick, &exact] {
            let info = &view.source_info;
            assert_eq!((info.width, info.height), (5120, 2880));
            assert_eq!(view.backend_id, "nvidia-avif");
            let edge = request.maximum_edge;
            assert_eq!((view.width, view.height), (edge, edge * 9 / 16));
            assert_eq!(view.rgba.len(), (view.width * view.height * 4) as usize);
            let pixels = view.rgba.as_chunks::<4>().0;
            assert!(pixels.iter().all(|p| p[3] == 255));
            assert!(pixels.iter().any(|p| p[0].abs_diff(p[2]) > 30));
        }
        if thumbnail {
            assert_eq!(quick.rgba.as_ref(), exact.rgba.as_ref());
        }
    }
}

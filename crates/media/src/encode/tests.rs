//! These encode on the real GPU and check the result with the FFmpeg command-line tools.

use super::*;
use crate::FrameTimes;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

const FRAMES: u64 = 30;
/// A forced keyframe, where a new viewer could join.
const JOIN: u64 = 20;

const PATCHES: [[u8; 3]; 5] = [
    [255, 0, 0],
    [0, 255, 0],
    [0, 0, 255],
    [255, 255, 255],
    [0, 0, 0],
];

fn texture_desc(size: Size, format: DXGI_FORMAT) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: size.width,
        Height: size.height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    }
}

/// Uploads an RGB picture as the capturer would deliver it.
fn texture(gpu: &Gpu, size: Size, mut rgb: impl FnMut(u32, u32) -> [u8; 3]) -> ID3D11Texture2D {
    let mut pixels = Vec::with_capacity((size.width * size.height * 4) as usize);
    for y in 0..size.height {
        for x in 0..size.width {
            let [r, g, b] = rgb(x, y);
            pixels.extend([b, g, r, 255]);
        }
    }
    let desc = D3D11_TEXTURE2D_DESC {
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        ..texture_desc(size, DXGI_FORMAT_B8G8R8A8_UNORM)
    };
    let data = D3D11_SUBRESOURCE_DATA {
        pSysMem: pixels.as_ptr().cast(),
        SysMemPitch: size.width * 4,
        SysMemSlicePitch: 0,
    };
    let mut texture = None;
    // SAFETY: `data` describes `pixels`, which outlives the call.
    unsafe {
        gpu.device
            .CreateTexture2D(&desc, Some(&data), Some(&mut texture))
            .unwrap();
    }
    texture.unwrap()
}

/// Five colour columns, with moving noise along the top.
fn frame(gpu: &Gpu, size: Size, id: u64) -> CapturedFrame {
    let mut noise = id as u32 + 1;
    let texture = texture(gpu, size, |x, y| {
        if y < size.height / 16 {
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            [(noise >> 24) as u8, (noise >> 16) as u8, (noise >> 8) as u8]
        } else {
            PATCHES[(x * 5 / size.width) as usize]
        }
    });
    CapturedFrame {
        hdr: false,
        texture,
        size,
        id: id + 1000,
        times: FrameTimes {
            composed: 1,
            captured: 2,
            ..Default::default()
        },
    }
}

fn config(codec: Codec, width: u32, height: u32) -> EncoderConfig {
    EncoderConfig {
        codec,
        size: Size { width, height },
        fps: 90,
        bitrate_bps: 40_000_000,
        look: Default::default(),
    }
}

/// Runs an FFmpeg tool, requires a clean exit without error messages, and returns its output.
fn run(tool: &str, args: &[&str], file: &Path) -> Vec<u8> {
    let bin = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../third_party/ffmpeg/bin");
    let output = Command::new(bin.join(tool))
        .args(["-v", "error", "-i"])
        .arg(file)
        .args(args)
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success() && errors.is_empty(), "{errors}");
    output.stdout
}

fn nal_types(data: &[u8]) -> Vec<u8> {
    data.windows(4)
        .filter(|w| w[..3] == [0, 0, 1])
        .map(|w| (w[3] >> 1) & 0x3f)
        .collect()
}

fn write(name: &str, packets: &[EncodedFrame]) -> PathBuf {
    let path = std::env::temp_dir().join(format!("tether-{}-{name}", std::process::id()));
    let stream: Vec<u8> = packets.iter().flat_map(|p| p.data.clone()).collect();
    std::fs::write(&path, stream).unwrap();
    path
}

/// Encodes a short stream and checks everything the viewer relies on.
fn round_trip(codec: Codec, width: u32, height: u32) {
    let gpu = Gpu::for_display(0).unwrap();
    if encoder_name(gpu.vendor, codec).is_err() {
        eprintln!("skipped: {codec:?} is not supported on {}", gpu.name);
        return;
    }
    let config = config(codec, width, height);
    let mut encoder = Encoder::new(&gpu, &config).unwrap();
    let mut packets = Vec::new();
    for id in 0..FRAMES {
        let packet = encoder
            .encode(&frame(&gpu, config.size, id), id == JOIN)
            .unwrap();
        assert_eq!(packet.id, id + 1000);
        assert_eq!(packet.size, config.size);
        assert_eq!((packet.times.composed, packet.times.captured), (1, 2));
        assert!(packet.times.encoded > 2);
        assert_eq!(packet.keyframe, id == 0 || id == JOIN, "frame {id}");
        if packet.keyframe && codec == Codec::Hevc {
            let types = nal_types(&packet.data);
            // VPS, SPS, PPS, then an IDR slice.
            for needed in [32, 33, 34] {
                assert!(types.contains(&needed), "frame {id} has NALs {types:?}");
            }
            assert!(types.contains(&19) || types.contains(&20), "{types:?}");
        }
        packets.push(packet);
    }

    let extension = match codec {
        Codec::Hevc => "h265",
        Codec::Av1 => "obu",
        Codec::H264 => "h264",
    };
    let coded = coded_size(&config);
    let whole = write(&format!("{width}x{height}.{extension}"), &packets);
    let joined = write(
        &format!("{width}x{height}-joined.{extension}"),
        &packets[JOIN as usize..],
    );

    let tags = "stream=width,height,pix_fmt,color_range,color_space,color_transfer,color_primaries";
    let info = run(
        "ffprobe",
        &["-show_entries", tags, "-of", "default=nk=0:nw=1"],
        &whole,
    );
    let info = String::from_utf8(info).unwrap();
    for expected in [
        format!("width={}", coded.width),
        format!("height={}", coded.height),
        "pix_fmt=yuv420p".into(),
        "color_range=tv".into(),
        "color_space=bt709".into(),
        "color_transfer=bt709".into(),
        "color_primaries=bt709".into(),
    ] {
        assert!(info.lines().any(|l| l == expected), "{expected} in {info}");
    }

    let frame_bytes = (coded.width * coded.height * 3 / 2) as usize;
    let decode = ["-fps_mode", "passthrough", "-f", "rawvideo", "-"];
    let all = run("ffmpeg", &decode, &whole);
    assert_eq!(all.len(), frame_bytes * FRAMES as usize);
    let tail = run("ffmpeg", &decode, &joined);
    assert_eq!(tail.len(), frame_bytes * (FRAMES - JOIN) as usize);
    // Both decodes must agree, or the keyframe did not start afresh.
    assert!(all.ends_with(&tail));

    let last = &all[all.len() - frame_bytes..];
    for (i, &patch) in PATCHES.iter().enumerate() {
        let x = (width as usize * (2 * i + 1)) / 10;
        assert_colour(last, coded, x, height as usize * 5 / 8, patch);
    }
    // The padding must not bleed into the last visible row, checked under the white patch.
    assert_colour(
        last,
        coded,
        width as usize * 7 / 10,
        height as usize - 1,
        PATCHES[3],
    );
    std::fs::remove_file(whole).unwrap();
    std::fs::remove_file(joined).unwrap();
}

/// Converts one decoded pixel with the BT.709 limited-range formula and compares it.
fn assert_colour(yuv: &[u8], size: Size, x: usize, y: usize, expected: [u8; 3]) {
    let (width, height) = (size.width as usize, size.height as usize);
    let chroma = y / 2 * (width / 2) + x / 2;
    let luma = (yuv[y * width + x] as f32 - 16.0) / 219.0;
    let cb = (yuv[width * height + chroma] as f32 - 128.0) / 224.0;
    let cr = (yuv[width * height * 5 / 4 + chroma] as f32 - 128.0) / 224.0;
    let red = luma + 1.5748 * cr;
    let blue = luma + 1.8556 * cb;
    let green = (luma - 0.2126 * red - 0.0722 * blue) / 0.7152;
    for (actual, expected) in [red, green, blue].into_iter().zip(expected) {
        let actual = actual * 255.0;
        assert!(
            (actual - expected as f32).abs() <= 6.0,
            "({x}, {y}): {actual} instead of {expected}"
        );
    }
}

#[test]
fn h264_2560x1440() {
    round_trip(Codec::H264, 2560, 1440);
}

#[test]
fn h264_odd_size() {
    round_trip(Codec::H264, 1367, 769);
}

#[test]
fn hevc_2880x1800() {
    round_trip(Codec::Hevc, 2880, 1800);
}

#[test]
fn hevc_2560x1440() {
    round_trip(Codec::Hevc, 2560, 1440);
}

#[test]
fn hevc_portrait() {
    round_trip(Codec::Hevc, 1080, 1920);
}

#[test]
fn hevc_odd_size() {
    round_trip(Codec::Hevc, 1367, 769);
}

#[test]
fn av1_2560x1440() {
    round_trip(Codec::Av1, 2560, 1440);
}

#[test]
fn av1_odd_size() {
    round_trip(Codec::Av1, 1367, 769);
}

/// A black-to-red vertical edge shows where the chroma samples sit.
#[test]
fn chroma_is_left_sited() {
    let gpu = Gpu::for_display(0).unwrap();
    let size = Size {
        width: 64,
        height: 32,
    };
    let target_desc = D3D11_TEXTURE2D_DESC {
        BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
        ..texture_desc(size, DXGI_FORMAT_NV12)
    };
    let staging_desc = D3D11_TEXTURE2D_DESC {
        Usage: D3D11_USAGE_STAGING,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        ..texture_desc(size, DXGI_FORMAT_NV12)
    };
    let (mut target, mut staging) = (None, None);
    // SAFETY: the descriptions are valid and the out-parameters are locals.
    unsafe {
        gpu.device
            .CreateTexture2D(&target_desc, None, Some(&mut target))
            .unwrap();
        gpu.device
            .CreateTexture2D(&staging_desc, None, Some(&mut staging))
            .unwrap();
    }
    let (target, staging) = (target.unwrap(), staging.unwrap());
    let converter = Converter::new(&gpu, size, Look::default(), &target).unwrap();

    // Red's share of chroma samples 3 to 5, which weigh columns 2n-1, 2n and 2n+1 by 1-2-1.
    // A plain 2x2 box would give 0, 1, 1 and then 0, 0.5, 1.
    for (edge, shares) in [(8, [0.0, 0.75, 1.0]), (9, [0.0, 0.25, 1.0])] {
        let source = texture(
            &gpu,
            size,
            |x, _| if x < edge { [0; 3] } else { [255, 0, 0] },
        );
        converter.convert(&source).unwrap();
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: the staging texture matches the target. The interleaved chroma plane starts
        // after `height` rows, and row 4 of it is inside the mapping.
        let row = unsafe {
            gpu.context.CopyResource(&staging, &target);
            gpu.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))
                .unwrap();
            let start = (size.height as usize + 4) * map.RowPitch as usize;
            let row = std::slice::from_raw_parts(map.pData.cast::<u8>().add(start), 64).to_vec();
            gpu.context.Unmap(&staging, 0);
            row
        };
        for (n, share) in (3..).zip(shares) {
            let expected = 128.0 + 112.0 * share;
            let actual = row[n * 2 + 1] as f32;
            assert!(
                (actual - expected).abs() <= 1.5,
                "edge {edge}, chroma {n}: {actual} instead of {expected}"
            );
        }
    }
}

/// Noise that cannot fit the bitrate must still give one packet per frame.
#[test]
fn survives_a_starved_bitrate() {
    let gpu = Gpu::for_display(0).unwrap();
    let config = EncoderConfig {
        bitrate_bps: 1_000_000,
        ..config(Codec::Hevc, 1920, 1080)
    };
    let mut encoder = Encoder::new(&gpu, &config).unwrap();
    for id in 0..10 {
        let packet = encoder.encode(&frame(&gpu, config.size, id), true).unwrap();
        assert!(packet.keyframe && !packet.data.is_empty());
    }
}

#[test]
fn bad_input_is_an_error() {
    let gpu = Gpu::for_display(0).unwrap();
    let good = config(Codec::Hevc, 1280, 720);
    for (width, height) in [
        (0, 720),
        (1280, 0),
        (16, 16),
        (16384, 16384),
        (100_000, 720),
    ] {
        let size = Size { width, height };
        let result = Encoder::new(&gpu, &EncoderConfig { size, ..good });
        assert!(
            matches!(result, Err(MediaError::Unsupported(_))),
            "{size:?}"
        );
    }
    assert!(Encoder::new(&gpu, &EncoderConfig { fps: 0, ..good }).is_err());

    let mut encoder = Encoder::new(&gpu, &good).unwrap();
    let wrong_size = Size {
        width: 640,
        height: 480,
    };
    let result = encoder.encode(&frame(&gpu, wrong_size, 0), false);
    assert!(matches!(result, Err(MediaError::Unsupported(_))));
}

#[test]
fn codec_follows_the_vendor() {
    assert!(encoder_name(Vendor::Intel, Codec::Av1).is_err());
    assert!(encoder_name(Vendor::Nvidia, Codec::Av1).is_err());
    assert!(encoder_name(Vendor::Other(0x1414), Codec::Hevc).is_err());
    assert_eq!(
        encoder_name(Vendor::Nvidia, Codec::Hevc).unwrap(),
        c"hevc_nvenc"
    );
    assert_eq!(encoder_name(Vendor::Amd, Codec::Av1).unwrap(), c"av1_amf");
    assert_eq!(encoder_name(Vendor::Amd, Codec::H264).unwrap(), c"h264_amf");
}

/// Needs none of the hardware: FFmpeg checks names and values before it touches the driver.
#[test]
fn ffmpeg_knows_every_option() {
    let all = [
        (c"hevc_qsv", Codec::Hevc),
        (c"hevc_amf", Codec::Hevc),
        (c"av1_amf", Codec::Av1),
        (c"hevc_nvenc", Codec::Hevc),
        (c"h264_qsv", Codec::H264),
        (c"h264_amf", Codec::H264),
        (c"h264_nvenc", Codec::H264),
    ];
    for (name, codec_of) in all {
        // SAFETY: the name is NUL-terminated.
        let codec = unsafe { sys::avcodec_find_encoder_by_name(name.as_ptr()) };
        assert!(!codec.is_null());
        let context = CodecContext::new(codec).unwrap();
        for fps in [90, 480, 900] {
            let config = EncoderConfig {
                fps,
                ..config(codec_of, 2560, 1440)
            };
            set_options(&context, &options(name, &config)).unwrap();
            if codec_of == Codec::Hevc {
                let look = Look {
                    hdr: true,
                    sharp: true,
                };
                let config = EncoderConfig { look, ..config };
                set_options(&context, &options(name, &config)).unwrap();
            }
        }
    }
}

/// Lowering the bitrate must shrink the very next frames, and the stream must stay decodable.
#[test]
fn bitrate_changes_while_running() {
    let gpu = Gpu::for_display(0).unwrap();
    let config = EncoderConfig {
        fps: 60,
        bitrate_bps: 60_000_000,
        ..config(Codec::Hevc, 1920, 1080)
    };
    let mut encoder = Encoder::new(&gpu, &config).unwrap();
    if gpu.vendor == Vendor::Amd {
        assert!(!encoder.set_bitrate(8_000_000));
        return;
    }
    let mut decoder = crate::decode::Decoder::new(&gpu, Codec::Hevc).unwrap();
    let mut encode = |encoder: &mut Encoder, ids: std::ops::Range<u64>| {
        let mut noise = ids.start as u32 + 1;
        let (mut bytes, mut keyframes, count) = (0, 0, ids.end - ids.start);
        for id in ids {
            let texture = texture(&gpu, config.size, |_, _| {
                noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                [(noise >> 26) as u8 + 90; 3]
            });
            let source = CapturedFrame {
                hdr: false,
                texture,
                size: config.size,
                id,
                times: FrameTimes::default(),
            };
            let packet = encoder.encode(&source, false).unwrap();
            assert_eq!(decoder.decode(&packet).unwrap().id, id);
            bytes += packet.data.len() as u64;
            keyframes += u32::from(packet.keyframe);
        }
        (bytes * 8 * 60 / count, keyframes)
    };
    encode(&mut encoder, 0..5);
    let (high, _) = encode(&mut encoder, 5..20);
    assert!(encoder.set_bitrate(8_000_000));
    let (low, keyframes) = encode(&mut encoder, 20..40);
    assert!(encoder.set_bitrate(60_000_000));
    let (again, _) = encode(&mut encoder, 40..55);
    println!("{high} -> {low} ({keyframes} keyframes) -> {again} bit/s");
    assert!(low < high / 3, "{high} -> {low}");
    assert!(again > low * 2, "{low} -> {again}");
    // The driver starts afresh with one keyframe. Callers rely on it not being more.
    assert!(keyframes <= 1, "{keyframes}");
}

#[test]
fn default_bitrate_scales_and_is_bounded() {
    let mbps = |width, height, fps| default_bitrate_mbps(Size { width, height }, fps);
    assert_eq!(mbps(1920, 1080, 60), 12);
    assert_eq!(mbps(2880, 1800, 90), 47);
    assert_eq!(mbps(2560, 1440, 280), 103);
    assert_eq!(mbps(640, 480, 30), 10);
    assert_eq!(mbps(7680, 4320, 240), 150);
}

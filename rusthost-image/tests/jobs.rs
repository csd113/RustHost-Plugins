//! Synthetic rasters with known pixels, independent of external test data.

mod support;

use std::{borrow::Cow, io::Cursor};

use gif::{
    DisposalMethod::{Background, Keep, Previous},
    Encoder, Frame, Repeat,
};
use image_webp::{LoopCount, WebPDecoder};
use rusthost_plugin::protocol::code;
use serde_json::json;
use zune_png::{
    PngEncoder,
    zune_core::{bit_depth::BitDepth, colorspace::ColorSpace, options::EncoderOptions},
};

use support::{Test, convert, invoke};

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const CLEAR: [u8; 4] = [0; 4];
const HALF: [u8; 4] = [32, 140, 250, 128];
// Little-endian EXIF, one IFD entry, orientation 6 (90 degrees clockwise).
const ORIENTED_EXIF: &[u8] =
    b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0PRIVATE";

fn oriented_png() -> Test<Vec<u8>> {
    let pixels = [RED, GREEN, BLUE, HALF, CLEAR, RED];
    let options = EncoderOptions::new(2, 3, ColorSpace::RGBA, BitDepth::Eight);
    let mut encoder = PngEncoder::new(pixels.as_flattened(), options);
    encoder.add_exif_segment(ORIENTED_EXIF);
    let mut out = Vec::new();
    encoder
        .encode(&mut out)
        .map_err(|err| format!("PNG fixture: {err:?}"))?;
    Ok(out)
}

fn lossless(input: &[u8], expected: &[[u8; 4]]) -> Test {
    let mut decoder = WebPDecoder::new(Cursor::new(input))?;
    assert!(!decoder.is_lossy());
    assert!(decoder.has_alpha());
    assert!(!decoder.is_animated());
    let mut pixels = vec![0; decoder.output_buffer_size().ok_or("size")?];
    decoder.read_image(&mut pixels)?;
    assert_eq!(pixels, expected.as_flattened());
    Ok(())
}

#[test]
fn octet_stream_uses_content_and_preserves_strip_and_row_order() -> Test {
    // A 1 x 2 bottom-up BGR bitmap, with a pad byte after each row.
    let mut bmp = b"BM".to_vec();
    for field in [62_u32, 0, 54, 40, 1, 2] {
        bmp.extend(field.to_le_bytes());
    }
    bmp.extend([1, 0, 24, 0]);
    bmp.resize(54, 0);
    bmp.extend([255, 0, 0, 0, 0, 0, 255, 0]);

    let rgb = [255, 0, 0, 0, 0, 255];
    let mut tiff = Vec::new();
    let opts = EncoderOptions::new(1, 2, ColorSpace::RGB, BitDepth::Eight);
    zune_tiff::TiffEncoder::new(&rgb, opts)
        .encode(&mut tiff)
        .map_err(|err| format!("TIFF fixture: {err:?}"))?;
    for image in [bmp, tiff] {
        let png = convert(&image, json!({"format":"png"}))?;
        let mut decoder =
            zune_png::PngDecoder::new(zune_png::zune_core::bytestream::ZCursor::new(&png.file));
        let pixels = decoder
            .decode_raw()
            .map_err(|err| format!("PNG pixels: {err:?}"))?;
        assert_eq!(pixels, [RED, BLUE].as_flattened());
    }
    // Cross a JPEG MCU stripe so a short scanline read cannot skip rows.
    let jpeg = convert(
        &oriented_png()?,
        json!({"format":"jpeg","width":27,"height":39,"background":[1,2,3]}),
    )?;
    let answer = convert(&jpeg.file, json!({"width":9}))?;
    assert_eq!(
        WebPDecoder::new(Cursor::new(answer.file))?.dimensions(),
        (9, 13)
    );
    Ok(())
}

fn chunk(png: &mut Vec<u8>, tag: [u8; 4], bytes: &[u8]) -> Test {
    let mut crc = crc32fast::Hasher::new();
    crc.update(&tag);
    crc.update(bytes);
    png.extend(u32::try_from(bytes.len())?.to_be_bytes());
    png.extend(tag);
    png.extend(bytes);
    png.extend(crc.finalize().to_be_bytes());
    Ok(())
}

#[test]
fn compressed_data_must_end_exactly_at_the_raster_boundary() -> Test {
    // For this 1 x 1 GIF the 9-bit LZW end code crosses a sub-block
    // boundary after the only pixel. Filling the output is not yet EOF.
    let mut gif = b"GIF89a\x01\0\x01\0\xf7\0\0".to_vec();
    gif.resize(gif.len() + 768, 0);
    gif.extend([44, 0, 0, 0, 0, 1, 0, 1, 0, 0, 8, 2, 0, 1, 1, 4, 1, 4, 0, 59]);
    assert_eq!(
        convert(&gif, json!({}))?.result()?.get("frames"),
        Some(&json!(1))
    );

    // A full destination can mask a 128-byte PackBits run in a 1-byte strip.
    let mut tiff = Vec::new();
    let opts = EncoderOptions::new(1, 1, ColorSpace::Luma, BitDepth::Eight);
    let mut encoder = zune_tiff::TiffEncoder::new(&[66], opts);
    encoder.set_compression(zune_tiff::Compression::PackBits);
    encoder
        .encode(&mut tiff)
        .map_err(|err| format!("TIFF fixture: {err:?}"))?;
    let [run, 66] = tiff.last_chunk_mut::<2>().ok_or("no strip")? else {
        return Err("unexpected PackBits strip".into());
    };
    *run = 129;
    convert(&tiff, json!({}))?.refused(code::LIMIT_EXCEEDED);

    // A decoder may prefetch one byte beyond the LZW end code. The
    // four-byte strip must fail if StripByteCounts (tag 279) includes it.
    tiff.clear();
    encoder.set_compression(zune_tiff::Compression::Lzw);
    encoder
        .encode(&mut tiff)
        .map_err(|err| format!("TIFF fixture: {err:?}"))?;
    convert(&tiff, json!({}))?.result()?;
    let counts = tiff
        .windows(12)
        .position(|w| w == [23, 1, 4, 0, 1, 0, 0, 0, 4, 0, 0, 0])
        .ok_or("missing strip length")?;
    *tiff.get_mut(counts + 8).ok_or("strip length")? = 5;
    tiff.push(255);
    convert(&tiff, json!({}))?.refused(code::UNSUPPORTED_INPUT);

    // The first IDAT leaves the 32 KiB inflater dictionary partially filled.
    // The second can exhaust the input while still holding decoded bytes.
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(
        &mut png,
        *b"IHDR",
        &[0, 0, 0, 99, 0, 0, 1, 144, 8, 0, 0, 0, 0],
    )?;
    let data = miniz_oxide::deflate::compress_to_vec_zlib(&vec![0; 40_000], 0);
    let (first, last) = data.split_at_checked(8).ok_or("short zlib fixture")?;
    chunk(&mut png, *b"IDAT", first)?;
    chunk(&mut png, *b"IDAT", last)?;
    chunk(&mut png, *b"IEND", &[])?;
    let inspected = invoke(&png, "inspect", json!({}), json!({}), false)?;
    assert_eq!(inspected.result()?.get("height"), Some(&json!(400)));
    Ok(())
}

#[test]
fn orientation_precedes_crop_and_exif_requires_both_grants() -> Test {
    let png = oriented_png()?;
    let info = invoke(&png, "inspect", json!({}), json!({}), false)?;
    assert_eq!(info.result()?.get("width"), Some(&json!(3)));
    let image = convert(
        &png,
        json!({"crop":{"x":1,"y":0,"width":2,"height":2},"rotate":90,"flip_horizontal":true}),
    )?;
    lossless(&image.file, &[BLUE, HALF, RED, GREEN])?;
    assert!(!image.file.windows(7).any(|w| w == b"PRIVATE"));
    let exif = "convert-with-exif";
    invoke(&png, exif, json!({}), json!({}), false)?.refused(code::NOT_APPROVED);
    let enabled = json!({"allow_exif":true});
    let stripped = invoke(&png, "convert", json!({}), enabled.clone(), false)?;
    assert!(
        WebPDecoder::new(Cursor::new(stripped.file))?
            .exif_metadata()?
            .is_none()
    );
    let retained = invoke(&png, exif, json!({}), enabled, false)?;
    let metadata = WebPDecoder::new(Cursor::new(retained.file))?
        .exif_metadata()?
        .ok_or("missing EXIF")?;
    assert!(metadata.ends_with(b"PRIVATE"));
    assert_eq!(metadata.get(18..20), Some([1, 0].as_slice()));
    Ok(())
}

#[test]
fn transparency_survives_a_false_vp8l_hint_and_lossy_encoding() -> Test {
    let mut file = convert(&oriented_png()?, json!({}))?.file;
    assert_eq!(file.get(12..16), Some(b"VP8L".as_slice()));
    *file.get_mut(24).ok_or("alpha hint")? &= !16;
    let pixels = [CLEAR, BLUE, RED, RED, HALF, GREEN];
    lossless(&convert(&file, json!({}))?.file, &pixels)?;
    convert(&file, json!({"format":"jpeg"}))?.refused(code::INVALID_ARGUMENTS);
    let jpeg = convert(&file, json!({"format":"jpeg","background":[255,255,255]}))?;
    assert!(jpeg.file.starts_with(&[255, 216]));
    let lossy = convert(&file, json!({"lossless":false,"quality":100}))?;
    let mut decoder = WebPDecoder::new(Cursor::new(lossy.file))?;
    assert!(decoder.is_lossy() && decoder.has_alpha());
    let mut rgba = [0; 24];
    decoder.read_image(&mut rgba)?;
    assert!(
        rgba.iter()
            .skip(3)
            .step_by(4)
            .eq(pixels.iter().map(|[_, _, _, a]| a))
    );
    convert(&file, json!({"quality":90}))?.refused(code::INVALID_ARGUMENTS);
    Ok(())
}

fn sequence(repeat: Option<Repeat>) -> Test<Vec<u8>> {
    let mut bytes = Vec::new();
    let palette = [0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255];
    let mut encoder = Encoder::new(&mut bytes, 4, 1, &palette)?;
    if let Some(repeat) = repeat {
        encoder.set_repeat(repeat)?;
    }
    for (left, delay, dispose, row) in [
        (0, 18, Keep, [1, 0, 1].as_slice()),
        (1, 26, Previous, &[2, 2]),
        (2, 33, Background, &[3, 3]),
        (0, 41, Keep, &[0, 1]),
    ] {
        encoder.write_frame(&Frame {
            delay,
            dispose,
            left,
            width: row.len().try_into()?,
            height: 1,
            transparent: Some(0),
            buffer: Cow::Borrowed(row),
            ..Frame::default()
        })?;
    }
    encoder.into_inner()?;
    Ok(bytes)
}

#[test]
fn animation_replaces_the_composited_canvas_and_counts_complete_plays() -> Test {
    for (repeat, plays) in [
        (None, 1),
        (Some(Repeat::Infinite), 0),
        (Some(Repeat::Finite(1)), 2),
        (Some(Repeat::Finite(2)), 3),
    ] {
        let gif = sequence(repeat)?;
        let webp = convert(&gif, json!({}))?;
        let mut decoder = WebPDecoder::new(Cursor::new(webp.file))?;
        assert_eq!(decoder.num_frames(), 4);
        let count = match decoder.loop_count() {
            LoopCount::Forever => 0,
            LoopCount::Times(n) => n.get(),
        };
        assert_eq!(count, plays);
        for (delay, pixels) in [
            (180, [RED, CLEAR, RED, CLEAR]),
            (260, [RED, GREEN, GREEN, CLEAR]),
            (330, [RED, CLEAR, BLUE, BLUE]),
            (410, [RED, RED, CLEAR, CLEAR]),
        ] {
            let mut frame = [0; 16];
            assert_eq!(decoder.read_frame(&mut frame)?, delay);
            assert_eq!(&frame, pixels.as_flattened());
        }
    }
    let overflow = sequence(Some(Repeat::Finite(u16::MAX)))?;
    convert(&overflow, json!({}))?.refused(code::UNSUPPORTED_INPUT);
    Ok(())
}

fn animated_webp() -> Test<Vec<u8>> {
    let mut input = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\x1e\0\0\0\x03\0\0\0\0\0".to_vec();
    input.extend(b"ANIM\x06\0\0\0\0\0\0\0\x03\0");
    // A full-width blend follows a partial disposal. Red outside the
    // disposed rectangle must survive. X coordinates are in two-pixel units.
    for (x, delay, flags, pixels) in [
        (0, 137, 2, [RED, RED, BLUE].as_slice()),
        (1, 201, 3, &[HALF, GREEN]),
        (0, 99, 0, &[[0, 0, 255, 128], CLEAR, CLEAR, GREEN]),
    ] {
        let mut encoded = Vec::new();
        image_webp::WebPEncoder::new(&mut encoded).encode(
            pixels.as_flattened(),
            pixels.len().try_into()?,
            1,
            image_webp::ColorType::Rgba8,
        )?;
        let payload = encoded.get(12..).ok_or("frame payload")?;
        input.extend(b"ANMF");
        input.extend(u32::try_from(payload.len() + 16)?.to_le_bytes());
        input.extend([x, 0, 0, 0, 0, 0]);
        input.extend([u8::try_from(pixels.len() - 1)?, 0, 0, 0, 0, 0]);
        input.extend([delay, 0, 0, flags]);
        input.extend(payload);
    }
    input.extend(b"EXIF");
    input.extend(u32::try_from(ORIENTED_EXIF.len())?.to_le_bytes());
    input.extend(ORIENTED_EXIF);
    if ORIENTED_EXIF.len() % 2 != 0 {
        input.push(0);
    }
    input.extend(b"XMP \x06\0\0\0SECRET");
    let size = u32::try_from(input.len() - 8)?;
    input
        .get_mut(4..8)
        .ok_or("RIFF size")?
        .copy_from_slice(&size.to_le_bytes());
    Ok(input)
}

#[test]
fn webp_disposes_only_the_previous_rectangle_and_previews_the_first_canvas() -> Test {
    let mut input = animated_webp()?;
    let info = invoke(&input, "inspect", json!({}), json!({}), false)?;
    assert_eq!(
        info.result()?,
        &json!({"format":"webp","width":1,"height":4,"alpha":true,
        "frames":3,"duration_ms":437,"play_count":3,"bytes":input.len()})
    );
    let out = convert(&input, json!({"flip_vertical":true}))?;
    let mut decoder = WebPDecoder::new(Cursor::new(&out.file))?;
    assert_eq!(decoder.dimensions(), (1, 4));
    assert_eq!(decoder.num_frames(), 3);
    assert!(matches!(decoder.loop_count(), LoopCount::Times(n) if n.get() == 3));
    for (delay, pixels) in [
        (137, [CLEAR, BLUE, RED, RED]),
        (201, [GREEN, HALF, RED, RED]),
        (99, [GREEN, CLEAR, RED, [127, 0, 128, 255]]),
    ] {
        let mut frame = [0; 16];
        assert_eq!(decoder.read_frame(&mut frame)?, delay);
        assert_eq!(&frame, pixels.as_flattened());
    }
    let preview = json!({"width":2,"height":2});
    let thumb = invoke(
        &input,
        "thumbnail",
        preview.clone(),
        json!({"max_total_pixels":14}),
        false,
    )?;
    assert_eq!(thumb.result()?.get("frames"), Some(&json!(1)));
    lossless(&thumb.file, &[RED, [0, 0, 255, 128]])?;
    for file in [&out.file, &thumb.file] {
        assert!(!file.windows(7).any(|w| w == b"PRIVATE"));
        assert!(!file.windows(6).any(|w| w == b"SECRET"));
    }
    let lossy = convert(&input, json!({"lossless":false,"quality":85}))?;
    let roundtrip = convert(&lossy.file, json!({}))?;
    let mut vp8 = WebPDecoder::new(Cursor::new(roundtrip.file))?;
    let mut rgba = [0; 16];
    assert_eq!(vp8.read_frame(&mut rgba)?, 137);
    assert_eq!(vp8.read_frame(&mut rgba)?, 201);
    assert_eq!(rgba.get(11), Some(&128));
    convert(&input, json!({"format":"png"}))?.refused(code::UNSUPPORTED_INPUT);
    invoke(
        &input,
        "thumbnail",
        preview.clone(),
        json!({"max_frames":2}),
        false,
    )?
    .refused(code::LIMIT_EXCEEDED);
    // Break the last entropy stream without invalidating its dimensions.
    let last = input
        .windows(4)
        .rposition(|w| w == b"VP8L")
        .ok_or("last frame")?;
    input
        .get_mut(last + 13..last + 17)
        .ok_or("entropy")?
        .fill(255);
    invoke(&input, "thumbnail", preview, json!({}), false)?.refused(code::UNSUPPORTED_INPUT);
    Ok(())
}

#[test]
fn failed_jobs_leave_no_partial_frames_and_never_replace_files() -> Test {
    let mut gif = sequence(None)?;
    convert(&gif, json!({"format":"png"}))?.refused(code::UNSUPPORTED_INPUT);
    for limits in [
        json!({"max_output_bytes":160}),
        json!({"max_total_pixels":31}),
    ] {
        invoke(&gif, "convert", json!({}), limits, false)?.refused(code::LIMIT_EXCEEDED);
    }
    invoke(&gif, "convert", json!({}), json!({}), true)?.refused(code::INTERNAL);
    // Preserve the container and damage just the final LZW stream.
    let last = gif
        .windows(3)
        .rposition(|w| w == [0x21, 0xf9, 4])
        .ok_or("control block")?;
    *gif.get_mut(last + 8 + 10 + 2).ok_or("compressed data")? = 0xff;
    convert(&gif, json!({}))?.refused(code::UNSUPPORTED_INPUT);
    Ok(())
}

#[test]
fn heic_grid_and_auxiliary_alpha_are_budgeted_together() -> Test {
    // A partial second column forces two tiles on each of two planes.
    let pixels: Vec<_> = (0..32 * 528)
        .map(|i| if i % 528 < 512 { RED } else { HALF })
        .collect();
    let image = heic_rs::Image {
        width: 528,
        height: 32,
        layout: heic_rs::PixelLayout::Rgba8,
        data: pixels.as_flattened().to_vec(),
    };
    let mut heic = heic_rs::encode(&image, &heic_rs::EncodeOptions::lossless())?;
    invoke(
        &heic,
        "convert",
        json!({}),
        json!({"max_heic_tiles":3}),
        false,
    )?
    .refused(code::LIMIT_EXCEEDED);
    let webp = convert(&heic, json!({}))?;
    lossless(&webp.file, &pixels)?;
    let thumb = invoke(
        &heic,
        "thumbnail",
        json!({"width":132,"height":132}),
        json!({}),
        false,
    )?;
    assert_eq!(thumb.result()?.get("height"), Some(&json!(8)));
    // A decoder can treat this count as a capacity and still read all the
    // entries. A mismatched table must fail before decoding any tile.
    let table = heic
        .windows(4)
        .position(|w| w == b"iinf")
        .ok_or("no item table")?;
    heic.get_mut(table + 8..table + 10)
        .ok_or("no item count")?
        .fill(0);
    convert(&heic, json!({}))?.refused(code::UNSUPPORTED_INPUT);
    Ok(())
}

//! Exercise the real executable through the published plugin protocol.
//! No external media tools, codecs or fixture downloads.

use rusthost_plugin::{
    framing,
    protocol::{HostMessage, PluginMessage, Reply, code},
};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::Write,
    path::PathBuf,
    process::{self, Child, Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct Session {
    root: PathBuf,
    child: Child,
}

impl Drop for Session {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Session {
    fn start() -> TestResult<Self> {
        // Parallel tests can see the same clock tick in this process.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let session_id = NEXT.fetch_add(1, Ordering::Relaxed);
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let root =
            env::temp_dir().join(format!("transcode-{}-{stamp}-{session_id}", process::id()));
        fs::create_dir(&root)?;
        let child = Command::new(env!("CARGO_BIN_EXE_rusthost-transcode"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut session = Self { root, child };
        session.send(json!({
            "type":"hello","protocols":[1],
            "plugin":{"id":"rusthost-transcode","version":env!("CARGO_PKG_VERSION")},
            "state_dir":session.root,"limits":{"worker_threads":1},
            "settings":{"max_input_mib":1,"max_duration_seconds":1,
                        "max_pixels":65536,"max_waveform_bins":64},
            "secrets":{}
        }))?;
        assert!(matches!(session.read()?, PluginMessage::Ready(_)));
        Ok(session)
    }

    fn send(&mut self, message: Value) -> TestResult {
        let host: HostMessage = serde_json::from_value(message)?;
        let pipe = self.child.stdin.as_mut().ok_or("missing plugin pipe")?;
        pipe.write_all(&framing::encode(&host)?)?;
        pipe.flush()?;
        Ok(())
    }

    fn read(&mut self) -> TestResult<PluginMessage> {
        let pipe = self.child.stdout.as_mut().ok_or("missing plugin pipe")?;
        framing::read(pipe)?.ok_or_else(|| "plugin disconnected".into())
    }

    fn call(
        &mut self,
        id: u64,
        operation: &str,
        args: &Value,
        budget: u64,
        contents: &[u8],
    ) -> TestResult<Reply> {
        let dir = self.root.join(id.to_string());
        fs::create_dir(&dir)?;
        for name in ["in", "work", "out"] {
            fs::create_dir(dir.join(name))?;
        }
        let source = dir.join("in/recording");
        fs::write(&source, contents)?;
        self.send(json!({
            "type":"call","id":id,"operation":format!("rusthost-transcode.{operation}"),
            "caller":{"kind":"operator"},"args":args,"timeout_ms":10000,
            "job":{"id":id.to_string(),"dir":dir,"max_output_bytes":budget,
                  "inputs":[{"slot":"source","path":"in/recording","media":"application/octet-stream","size":contents.len()}]}
        }))?;
        let reply = loop {
            match self.read()? {
                PluginMessage::Progress(p) if p.call == id => (),
                PluginMessage::Reply(r) if r.call == id => break r,
                _ => return Err("unexpected SDK frame".into()),
            }
        };
        assert_eq!(fs::read(source)?, contents);
        assert!(fs::read_dir(dir.join("work"))?.next().is_none());
        assert_eq!(fs::read_dir(dir.join("out"))?.count(), reply.outputs.len());
        Ok(reply)
    }
}

fn stereo() -> Vec<u8> {
    // Five 8 kHz sample frames. Opposite phase in frame 1, full negative
    // scale on the left in frame 3, silence elsewhere.
    let mut bytes = b"RIFF\x38\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0".to_vec();
    bytes.extend(8000_u32.to_le_bytes());
    bytes.extend(32000_u32.to_le_bytes());
    bytes.extend(b"\x04\0\x10\0data\x14\0\0\0");
    for s in [0, 0, 16384, -16384, 0, 0, i16::MIN, 0, 0, 0] {
        bytes.extend(s.to_le_bytes());
    }
    bytes
}

#[test]
fn stereo_levels_include_the_partial_last_bin() -> TestResult {
    let mut session = Session::start()?;
    let reply = session.call(1, "waveform", &json!({"bins":2}), 4096, &stereo())?;
    let (levels, files) = reply.into_outcome().ok_or("invalid reply")??;
    assert_eq!(files.len(), 0);
    assert_eq!(levels.get("samples"), Some(&json!(5)));
    assert_eq!(levels.get("duration_us"), Some(&json!(625)));
    assert_eq!(levels.get("peak"), Some(&json!([0.5, 1.0])));
    let levels = levels
        .get("rms")
        .and_then(Value::as_array)
        .ok_or("missing RMS")?;
    let [a, b] = levels.as_slice() else {
        return Err("expected two bins".into());
    };
    assert!((a.as_f64().ok_or("invalid RMS")? - (0.5_f64 / 6.0).sqrt()).abs() < 1e-12);
    assert_eq!(b, &json!(0.5));
    Ok(())
}

#[test]
fn a_failed_write_publishes_nothing_and_the_next_job_succeeds() -> TestResult {
    let mut session = Session::start()?;
    let args = json!({"format":"wav"});
    let failed = session.call(1, "audio", &args, 48, &stereo())?;
    assert_eq!(
        failed.error.ok_or("expected rejection")?.code,
        code::LIMIT_EXCEEDED
    );
    assert!(failed.outputs.is_empty() && failed.result.is_none());
    let success = session.call(2, "audio", &args, 4096, &stereo())?;
    let (_, files) = success.into_outcome().ok_or("invalid reply")??;
    let [file] = files.as_slice() else {
        return Err("expected one file".into());
    };
    assert_eq!(file.path, "out/audio.wav");
    let result = fs::read(session.root.join("2/out/audio.wav"))?;
    assert_eq!(result.get(44..), stereo().get(44..));
    Ok(())
}

#[test]
fn probe_counts_flac_frames_when_the_stream_total_is_unknown() -> TestResult {
    // One constant mono block of 8,800 silent samples at 8 kHz. STREAMINFO
    // omits the sample total. The job permits just one second of media.
    let mut flac = b"fLaC\x80\0\0\x22".to_vec();
    flac.extend(8800_u16.to_be_bytes().repeat(2));
    flac.extend([0; 6]);
    flac.extend(((8000_u64 << 44) | (15 << 36)).to_be_bytes());
    flac.extend([0; 16]);
    flac.extend([
        0xff, 0xf8, 0x74, 8, 0, 0x22, 0x5f, 0x8b, 0, 0, 0, 0x1c, 0xce,
    ]);
    let mut session = Session::start()?;
    let reply = session.call(1, "probe", &json!({}), 4096, &flac)?;
    assert_eq!(
        reply.error.ok_or("expected duration limit")?.code,
        code::LIMIT_EXCEEDED
    );
    Ok(())
}

// Two synthetic 16x16 black IDR pictures encoded by the plugin. Keep the
// 256 ms soundtrack intact when only the first 128 ms of video is visible.
fn movie(path: &std::path::Path, duration: u64, last_audio: i64) -> TestResult<Vec<u8>> {
    use oxideav_core::{CodecId, CodecParameters, Packet, StreamInfo, TimeBase};
    use oxideav_mp4::{Mp4MuxerOptions, TrackEditList, demux::EditListEntry, muxer};

    let mut params = CodecParameters::video(CodecId::new("h264"));
    params.width = Some(16);
    params.height = Some(16);
    params.extradata = vec![
        1, 0x42, 0x80, 10, 0xff, 0xe1, 0, 8, 0x67, 0x42, 0x80, 10, 0x96, 0x52, 0x3c, 0x80, 1, 0, 4,
        0x68, 0xce, 0x0f, 0xc8,
    ];
    let time_base = TimeBase::from_rate(1000);
    let video = StreamInfo {
        index: 0,
        params,
        time_base,
        start_time: Some(0),
        duration: Some(256),
    };
    let audio_time = TimeBase::from_rate(32_000);
    let mut audio = CodecParameters::audio(CodecId::new("aac"));
    audio.sample_rate = Some(32_000);
    audio.channels = Some(1);
    audio.extradata = vec![0x12, 0x88];
    let sound = StreamInfo {
        index: 1,
        params: audio,
        time_base: audio_time,
        start_time: Some(0),
        duration: Some(7 * 1024 + last_audio),
    };
    let edit = TrackEditList::default().with_entries(vec![EditListEntry {
        segment_duration: duration,
        media_time: 0,
        media_rate_integer: 1,
        media_rate_fraction: 0,
    }]);
    let options = Mp4MuxerOptions::default()
        .with_movie_timescale(1000)
        .with_track_edit_lists(vec![edit]);
    let mut mux = muxer::open_with_options(
        Box::new(fs::File::create_new(path)?),
        &[video, sound],
        options,
    )?;
    mux.write_header()?;
    for (pts, picture) in [
        (
            0,
            vec![
                0, 0, 0, 11, 0x65, 0x88, 0x80, 0x40, 0x0f, 0x26, 0x28, 0, 8, 0xb6, 0xe0,
            ],
        ),
        (
            128,
            vec![
                0, 0, 0, 11, 0x65, 0x88, 0x80, 0x20, 3, 0xc9, 0x8a, 0, 2, 0x2d, 0xb8,
            ],
        ),
    ] {
        let packet = Packet::new(0, time_base, picture)
            .with_dts(pts)
            .with_pts(pts)
            .with_duration(128)
            .with_keyframe(true);
        mux.write_packet(&packet)?;
    }
    // The last AAC-LC packet can present fewer than 1024 samples.
    for i in 0..8 {
        let packet = Packet::new(1, audio_time, vec![0, 0, 0x20, 7])
            .with_dts(i * 1024)
            .with_pts(i * 1024)
            .with_duration(if i == 7 { last_audio } else { 1024 })
            .with_keyframe(true);
        mux.write_packet(&packet)?;
    }
    mux.write_trailer()?;
    drop(mux);
    Ok(fs::read(path)?)
}

#[test]
fn mp4_presentation_limits_apply_to_each_track() -> TestResult {
    let mut session = Session::start()?;
    let cut = movie(&session.root.join("cut.mp4"), 128, 1024)?;
    let reply = session.call(1, "video", &json!({}), 65536, &cut)?;
    assert_eq!(
        reply.error.ok_or("accepted a hidden picture")?.code,
        code::UNSUPPORTED_INPUT
    );
    assert!(reply.outputs.is_empty() && reply.result.is_none());

    let full = movie(&session.root.join("full.mp4"), 256, 512)?;
    let reply = session.call(2, "video", &json!({}), 65536, &full)?;
    let (result, files) = reply.into_outcome().ok_or("invalid reply")??;
    let [output] = files.as_slice() else {
        return Err("expected one movie".into());
    };
    assert_eq!(output.media, "video/webm");
    assert_eq!(result.pointer("/video/codec"), Some(&json!("vp9")));
    assert_eq!(result.pointer("/video/frames"), Some(&json!(2)));
    assert_eq!(result.pointer("/audio/codec"), Some(&json!("opus")));
    assert_eq!(result.get("duration_us"), Some(&json!(256_000)));

    // A request between pictures selects the displayed frame and reports
    // its own PTS, even when the decoder releases it only at end of stream.
    let reply = session.call(3, "frame", &json!({"time_us":200_000}), 1024, &full)?;
    let (picture, files) = reply.into_outcome().ok_or("invalid reply")??;
    let [frame] = files.as_slice() else {
        return Err("expected one picture".into());
    };
    assert_eq!(frame.media, "image/bmp");
    assert_eq!(picture.get("pts_us"), Some(&json!(128_000)));
    assert_eq!(frame.path, "out/frame.bmp");
    let bmp = fs::read(session.root.join("3/out/frame.bmp"))?;
    assert!(bmp.starts_with(b"BM"));
    assert_eq!(bmp.len(), 54 + 16 * 16 * 3);

    // The longer video must not extend the audio with codec padding.
    let reply = session.call(4, "waveform", &json!({"track":1, "bins":2}), 65536, &full)?;
    let (levels, _) = reply.into_outcome().ok_or("invalid reply")??;
    assert_eq!(levels.get("samples"), Some(&json!(7680)));
    assert_eq!(levels.get("duration_us"), Some(&json!(240_000)));
    Ok(())
}

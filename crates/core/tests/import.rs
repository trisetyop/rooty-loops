//! Butuh file t.wav/mp3/flac/ogg buatan ffmpeg (sine 440 Hz, 44.1 kHz, stereo, 2 dtk):
//! IMPORT_DIR=/folder cargo test -- --ignored
use daw_core::decode;

#[test]
#[ignore]
fn imports_all_formats() {
    let dir = std::path::PathBuf::from(std::env::var("IMPORT_DIR").unwrap());
    for ext in decode::EXTENSIONS {
        let clip = decode::load(&dir.join(format!("t.{ext}"))).unwrap();
        let peak = clip.channels[0].iter().fold(0f32, |m, s| m.max(s.abs()));
        println!(
            "{ext}: {} Hz, {} frame, puncak {peak}",
            clip.sample_rate,
            clip.len()
        );
        assert_eq!((clip.sample_rate, clip.channels.len()), (44_100, 2));
        assert!((clip.len() as i64 - 88_200).abs() < 3000 && peak > 0.05);
    }
}

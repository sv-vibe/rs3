//! The web app's two sounds. Every system can play a WAV file without another library.
use std::path::Path;

#[derive(Clone, Copy)]
pub enum Sound {
    Finished,
    Attention,
}

impl Sound {
    fn bytes(self) -> &'static [u8] {
        match self {
            Sound::Finished => include_bytes!("../../../sounds/completion.wav"),
            Sound::Attention => include_bytes!("../../../sounds/input.wav"),
        }
    }
}

/// Plays it unless it plays already, so many threads at once make one sound.
#[cfg(not(windows))]
pub fn play(sound: Sound, directory: &Path) {
    use std::{fs, process::{Command, Stdio}, sync::atomic::{AtomicBool, Ordering}, thread};
    static PLAYING: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];
    let is_playing = &PLAYING[sound as usize];
    if is_playing.swap(true, Ordering::Relaxed) {
        return;
    }
    let file = directory.join(match sound {
        Sound::Finished => "completion.wav",
        Sound::Attention => "input.wav",
    });
    let players: &[&str] = &["pw-play", "paplay", "aplay"];
    let started = thread::Builder::new().name("sound".into()).spawn(move || {
        let bytes = sound.bytes();
        if fs::metadata(&file).map_or(0, |held| held.len()) == bytes.len() as u64 || fs::write(&file, bytes).is_ok() {
            // One that is missing or finds no sound server gives way to the next.
            let _ = players.iter().any(|player| Command::new(player).arg(&file).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|status| status.success()));
        }
        is_playing.store(false, Ordering::Relaxed);
    });
    if started.is_err() {
        is_playing.store(false, Ordering::Relaxed);
    }
}

#[cfg(windows)]
pub fn play(sound: Sound, _: &Path) {
    use windows::{Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT, SND_NOSTOP}, core::PCWSTR};
    // SAFETY: with SND_MEMORY the name points to the sound, which is static.
    let _ = unsafe { PlaySoundW(PCWSTR(sound.bytes().as_ptr().cast()), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT | SND_NOSTOP) };
}

//! Optional Card playlist. Decoding uses embedded bytes only, never paths or URLs.
use crate::card::Track;
use rodio::{Decoder, OutputStream, OutputStreamBuilder, Sink, Source};
use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

pub fn decode(track: &Track) -> Result<Decoder<Cursor<Arc<[u8]>>>, String> {
    Decoder::builder()
        .with_data(Cursor::new(Arc::clone(&track.bytes)))
        .with_byte_len(track.bytes.len() as u64)
        .with_hint(&track.format)
        .build()
        .map_err(|_| "音频无法播放".to_string())
}

#[derive(Default)]
pub struct Player {
    pub tracks: Vec<Track>,
    index: usize,
    sink: Option<Sink>,
    stream: Option<OutputStream>,
    duration: Option<Duration>,
    error: Option<String>,
}

impl Player {
    pub fn playing(&self) -> bool {
        self.sink
            .as_ref()
            .is_some_and(|s| !s.is_paused() && !s.empty())
    }

    pub fn title(&self) -> String {
        if let Some(error) = &self.error {
            return error.clone();
        }
        let name = &self.tracks[self.index].title;
        if self.tracks.len() == 1 {
            name.clone()
        } else {
            format!("{}/{}  {}", self.index + 1, self.tracks.len(), name)
        }
    }

    pub fn progress(&self) -> f32 {
        match (&self.sink, self.duration) {
            (Some(sink), Some(total)) if !total.is_zero() => {
                (sink.get_pos().as_secs_f32() / total.as_secs_f32()).min(1.0)
            }
            _ => 0.0,
        }
    }

    fn start(&mut self) -> Result<(), String> {
        let source = decode(&self.tracks[self.index])?;
        self.duration = source.total_duration();
        if self.stream.is_none() {
            let mut stream = OutputStreamBuilder::open_default_stream()
                .map_err(|_| "未找到可用的音频设备".to_string())?;
            stream.log_on_drop(false);
            self.stream = Some(stream);
        }
        let sink = Sink::connect_new(self.stream.as_ref().unwrap().mixer());
        sink.append(source);
        self.sink = Some(sink);
        Ok(())
    }

    /// Zero toggles play/pause. Previous/next keep a stopped playlist silent.
    pub fn control(&mut self, step: i32) {
        if self.tracks.is_empty() {
            return;
        }
        self.error = None;
        if step == 0 {
            if let Some(sink) = &self.sink {
                if !sink.empty() {
                    if sink.is_paused() {
                        sink.play();
                    } else {
                        sink.pause();
                    }
                    return;
                }
            }
        } else {
            let play = self.playing();
            self.sink = None;
            self.index =
                (self.index as i32 + step.signum()).rem_euclid(self.tracks.len() as i32) as usize;
            if !play {
                return;
            }
        }
        self.error = self.start().err();
    }

    pub fn tick(&mut self) {
        if self.sink.as_ref().is_some_and(Sink::empty) {
            self.sink = None;
            if self.index + 1 < self.tracks.len() {
                self.index += 1;
                self.error = self.start().err();
            } else {
                self.stop();
                self.index = 0;
            }
        }
    }

    pub fn stop(&mut self) {
        self.sink = None;
        self.stream = None;
        self.error = None;
    }
}

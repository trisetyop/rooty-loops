//! Rekam dari perangkat masukan default.
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use daw_core::Clip;

/// Batas satu rekaman, supaya memori tidak habis.
const MAX_SECONDS: usize = 600;

pub struct Recorder {
    _stream: cpal::Stream,
    chunks: Receiver<Vec<f32>>,
    error: Arc<Mutex<Option<String>>>,
    device_channels: usize,
    take: Vec<Vec<f32>>,
    rate: u32,
    peak: f32,
}

impl Recorder {
    pub fn start() -> Result<Self, String> {
        let device = cpal::default_host()
            .default_input_device()
            .ok_or("mikrofon tidak ditemukan")?;
        let supported = device.default_input_config().map_err(|e| e.to_string())?;
        let config = supported.config();
        let (tx, chunks) = mpsc::channel();
        let error: Arc<Mutex<Option<String>>> = Arc::default();
        let stream = match supported.sample_format() {
            SampleFormat::F32 => build::<f32>(&device, config, tx, error.clone()),
            SampleFormat::I16 => build::<i16>(&device, config, tx, error.clone()),
            SampleFormat::U16 => build::<u16>(&device, config, tx, error.clone()),
            SampleFormat::I32 => build::<i32>(&device, config, tx, error.clone()),
            other => return Err(format!("format sampel tidak didukung: {other}")),
        }?;
        stream.play().map_err(|e| e.to_string())?;
        let device_channels = config.channels as usize;
        Ok(Self {
            _stream: stream,
            chunks,
            error,
            device_channels,
            take: vec![Vec::new(); device_channels.min(2)],
            rate: config.sample_rate,
            peak: 0.0,
        })
    }

    /// Ambil data dari callback. Panggil tiap frame GUI.
    pub fn poll(&mut self) {
        self.peak *= 0.85;
        for chunk in self.chunks.try_iter() {
            for frame in chunk.chunks_exact(self.device_channels) {
                for (out, &s) in self.take.iter_mut().zip(frame) {
                    out.push(s);
                    self.peak = self.peak.max(s.abs());
                }
            }
        }
    }

    pub fn level(&self) -> f32 {
        self.peak.min(1.0)
    }

    pub fn seconds(&self) -> f32 {
        self.take[0].len() as f32 / self.rate as f32
    }

    pub fn is_full(&self) -> bool {
        self.take[0].len() >= self.rate as usize * MAX_SECONDS
    }

    pub fn error(&self) -> Option<String> {
        self.error.lock().unwrap().clone()
    }

    pub fn finish(mut self) -> Clip {
        self.poll();
        Clip::new(self.rate, self.take)
    }
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    tx: mpsc::Sender<Vec<f32>>,
    error: Arc<Mutex<Option<String>>>,
) -> Result<cpal::Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let mut remaining = config.sample_rate as usize * MAX_SECONDS * config.channels as usize;
    device
        .build_input_stream(
            config,
            move |data: &[T], _: &cpal::InputCallbackInfo| {
                let n = data.len().min(remaining);
                if n > 0 {
                    remaining -= n;
                    let chunk = data[..n].iter().map(|&s| f32::from_sample_(s)).collect();
                    let _ = tx.send(chunk);
                }
            },
            move |e| *error.lock().unwrap() = Some(e.to_string()),
            None,
        )
        .map_err(|e| e.to_string())
}

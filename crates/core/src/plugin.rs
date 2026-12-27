//! Sambungan plugin eksternal. Mesin hanya mengenal trait ini; host VST3 ada
//! di aplikasi, sehingga mesin tetap bisa dites tanpa plugin sungguhan.
use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

pub type SlotId = u64;

/// Batas insert plugin per track mixer.
pub const MAX_INSERT_PLUGINS: usize = 8;

/// Satu pemakaian plugin di proyek: sebagai instrumen atau efek insert.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Slot {
    pub id: SlotId,
    pub name: String,
    /// Lokasi bundel `.vst3` saat dipilih.
    pub path: String,
    #[serde(default)]
    pub bypass: bool,
    /// State buram milik plugin; disimpan sebagai data biner di file proyek.
    #[serde(skip)]
    pub state: Arc<Vec<u8>>,
}

pub trait Processor: Send {
    /// `offset` = frame di dalam blok `process` berikutnya.
    fn note_on(&mut self, offset: usize, key: u8, velocity: u8);
    fn note_off(&mut self, offset: usize, key: u8);
    /// Stereo, diolah di tempat. Instrumen mengabaikan masukan.
    fn process(&mut self, audio: &mut [[f32; 2]], bpm: f32);
}

pub type Processors = HashMap<SlotId, Box<dyn Processor>>;

/// Keluaran plugin tidak dipercaya: satu NaN saja akan merusak delay dan
/// filter di belakangnya selamanya.
pub(crate) fn sanitize(audio: &mut [[f32; 2]]) {
    for s in audio.iter_mut().flatten() {
        *s = if s.is_finite() {
            s.clamp(-8.0, 8.0)
        } else {
            0.0
        };
    }
}

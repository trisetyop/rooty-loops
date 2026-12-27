<p align="center">
  <img src="assets/logo.png" alt="Rooty Loops" width="160" />
</p>

# Rooty Loops

**Open-source digital audio workstation.**

DAW bertahap ala FL Studio, ditulis dengan Rust. Saat ini: **Tahap 7, editor suara + Channel Rack + piano roll + playlist + mixer + MIDI + automasi + VST3**.

## Menjalankan
1. Pasang Rust: https://rustup.rs
2. Khusus Linux (Debian/Ubuntu): `sudo apt install libasound2-dev libxcb1-dev pkg-config build-essential`
   (dialog Buka/Simpan butuh xdg-desktop-portal, umumnya sudah ada di desktop).
3. `cargo run --release` atau `cargo run --release -- file.wav`

## Fitur
- Buka WAV, MP3, FLAC, OGG Vorbis (maks. 2 channel), simpan WAV 32-bit float
- Rekam mikrofon (tombol R), disisipkan di kursor atau mengganti seleksi, maks. 10 menit per rekaman
- Dokumen baru (Ctrl+N)
- Resampling windowed-sinc saat tempel/rekam, interpolasi kubik saat putar
- Waveform, zoom (scroll), geser (shift+scroll), seleksi (drag)
- Putar/stop, loop
- Cut, copy, paste, hapus, trim, hening, fade in/out, normalize, reverse, gain ±3 dB
- Undo/redo (100 langkah)

Pintasan: Spasi, R, Ctrl+N/O/S/A/Z/Y/X/C/V, Ctrl+T (trim), Delete.

Di macOS, izinkan akses mikrofon saat diminta. Pakai headphone saat merekam di atas audio lain.

## Channel Rack
- Banyak pattern (baru, duplikat, hapus, ganti nama), 16/32/64 step
- Step sequencer, BPM 40-260, swing, volume master
- Instrumen: sampler (drum bawaan, file, atau seleksi editor) dan synth
- Synth: sine/triangle/saw/square, cutoff, ADSR
- Per channel: mute, solo, volume, pan, transpose
- Render pattern aktif ke editor, lalu Simpan sebagai WAV
- Spasi = putar/stop

## Piano roll (tombol 🎹)
- Alat: **Gambar** (klik+tarik not baru, tarik badan not untuk pindah, tarik tepi kiri/kanan untuk ubah panjang, klik kanan untuk hapus), **Potong** (klik bagian tengah not untuk membelah jadi dua), dan **Pilih** (kotak seleksi / Shift+klik).
- Template chord: pilih Major, Minor, Dim, Aug, Sus2, Sus4, Power (5th), Maj7, Min7, Dom7, Dim7, atau Add9 lalu klik di grid untuk langsung menaruh chord.
- Copas lintas channel/pattern: `Ctrl+A` (pilih semua), `Ctrl+C` (salin), `Ctrl+X` (potong/cut), `Ctrl+V` (tempel), `Delete` (hapus not terpilih).
- Klik tuts untuk mendengar nada. Penamaan nada seperti FL Studio (C5 = MIDI 60).
- Sampel diputar sampai habis, kecuali "Potong sesuai panjang not" dicentang.

Catatan: perubahan pengaturan instrumen berlaku
mulai not berikutnya. Demo: Pattern 1 = beat dan bass, Pattern 2 = ditambah melodi.

## Playlist
- 8 track, susun pattern per bar. Klik = taruh/pilih, klik kanan = hapus.
- "Putar lagu" memutar seluruh susunan; "Render lagu ke editor" lalu Simpan = WAV.

## Mixer
- Master + 8 insert: fader, pan, mute, meter. Kolom **Mix** di Channel Rack memilih insert (0 = master).
- Efek per track (urutan tetap): EQ 3 band, compressor, delay sinkron tempo, reverb.
- Limiter di master mencegah suara pecah. Ikut berlaku pada render.
- Pemutaran di tab Editor tidak melewati mixer.
- Proyek dari tahap 5 tetap bisa dibuka.

## MIDI dan keyboard PC
- Bar "Mainkan" memilih instrumen. Saat piano roll terbuka di Channel Rack, instrumennya mengikuti piano roll.
- MIDI: pilih port (tombol ↻ memindai ulang). Yang dibaca: note on/off dan velocity. Pitch bend, knob, dan pedal sustain belum.
- Keyboard PC (aktifkan dulu): Z..M satu oktaf, Q ke atas satu oktaf berikutnya; baris di atasnya untuk tuts hitam.
- "Rekam not" (di Rack/Mixer) merekam ke pattern, dikuantisasi ke 1/16. Velocity tampak sebagai terang-gelap not, belum bisa diedit.

## Automasi
- Tab Automasi, "+ Automasi": volume, pan, delay, atau reverb per track mixer, dan cutoff per synth.
- Klik = tambah titik, tarik = geser, klik kanan = hapus. Garis antar titik lurus.
- Hanya berlaku saat memutar lagu dan "Render lagu ke editor", bukan saat memutar satu pattern.

## Plugin VST3
- Instrumen: **+ VST3** di Channel Rack. Efek: **+ Efek** di Mixer (master atau insert, maks. 8 per track), dijalankan sebelum efek bawaan.
- Folder standar dipindai otomatis (Windows: `C:\Program Files\Common Files\VST3`; macOS: `Library/Audio/Plug-Ins/VST3`; Linux: `~/.vst3`, `/usr/lib/vst3`). Lokasi lain: "Tambah folder…".
- Tombol 🎛 membuka panel parameter; "Jendela asli plugin" membuka tampilan bawaannya.
- Pengaturan plugin ikut tersimpan di `.rdaw` dan dipakai saat render.
- Plugin yang tidak ditemukan diberi tanda ⚠ dan pengaturannya tetap disimpan.
- Demi keamanan, file proyek hanya boleh memuat plugin yang ada di folder plugin Anda.

Batasan:
- Plugin berjalan di proses yang sama. **Plugin yang crash ikut menutup Rooty Loops**, jadi sering-seringlah menyimpan.
- Keluaran stereo utama saja: tanpa multi-output, sidechain, atau kompensasi latensi.
- Satu bundel `.vst3` berisi banyak plugin: hanya yang pertama yang dimuat.
- Parameter plugin belum bisa diautomasi. Pitch bend, CC, dan pedal sustain belum diteruskan.

## Proyek
- Simpan/buka file `.rdaw` (pattern, playlist, instrumen, dan sampel jadi satu file).
- Di Rack/Playlist: Ctrl+S simpan, Ctrl+Shift+S simpan sebagai, Ctrl+O buka, Ctrl+N baru.
- `cargo run --release -- lagu.rdaw`
- Audio di tab Editor **tidak** masuk ke file proyek; simpan sebagai WAV.

## Struktur
- `crates/core` : mesin audio tanpa GUI (dipakai lagi oleh DAW)
- `crates/app`  : GUI (egui) dan pemutaran (cpal)

## Peta jalan
| Tahap | Isi | Setara di FL Studio |
|---|---|---|
| 1 (selesai) | Editor suara | Edison |
| 2 (selesai) | Rekam mikrofon, MP3/FLAC, resampling yang lebih baik | Edison |
| 3 (selesai) | Mesin mixing realtime, tempo/BPM, sampler, step sequencer | Channel Rack |
| 4 (selesai) | Pattern dan piano roll, synth sederhana | Piano Roll |
| 5 (selesai) | Timeline aransemen, simpan proyek | Playlist |
| 6 (selesai) | Mixer, insert efek (EQ, delay, reverb, compressor), export lagu | Mixer |
| 7a (selesai) | MIDI keyboard, rekam not, automasi | Automation clip |
| 7b (selesai) | Plugin VST3: instrumen dan efek | Plugin |
| Berikutnya | Automasi parameter plugin, CLAP | |
